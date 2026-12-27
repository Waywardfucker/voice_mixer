//! Аудио-движок: захват микрофона (cpal), захват звука отдельных процессов
//! (WASAPI / PipeWire), микширование и вывод в виртуальный кабель (cpal).

use crate::config::{Config, VoiceCfg};
use crate::dsp::{smooth_coef, MicDsp, MicParams};
use crate::voice::VoiceFx;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::collections::{HashSet, VecDeque};
#[cfg(windows)]
use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn voice_time_counts_only_while_voice_fx_runs() {
        let mut usage = VoiceUsageClock::default();
        assert_eq!(usage.add_processed_frames(48_000, 48_000), None);
        usage.select_voice(Some("robot".into()));
        assert_eq!(usage.add_processed_frames(24_000, 48_000), None);
        assert_eq!(
            usage.add_processed_frames(24_000, 48_000),
            Some(("robot".into(), 1))
        );
        usage.select_voice(None);
        assert_eq!(usage.add_processed_frames(48_000, 48_000), None);
    }

    #[test]
    fn voice_switch_discards_partial_time_from_previous_preset() {
        let mut usage = VoiceUsageClock::default();
        usage.select_voice(Some("robot".into()));
        usage.add_processed_frames(24_000, 48_000);
        usage.select_voice(Some("ghost".into()));
        assert_eq!(usage.add_processed_frames(24_000, 48_000), None);
    }
}

#[derive(Default)]
struct VoiceUsageClock {
    voice_id: Option<String>,
    pending_frames: usize,
}

impl VoiceUsageClock {
    fn select_voice(&mut self, voice_id: Option<String>) {
        if self.voice_id != voice_id {
            self.voice_id = voice_id;
            self.pending_frames = 0;
        }
    }

    fn add_processed_frames(&mut self, frames: usize, sample_rate: usize) -> Option<(String, u64)> {
        let voice_id = self.voice_id.as_ref()?;
        if sample_rate == 0 {
            return None;
        }
        self.pending_frames = self.pending_frames.saturating_add(frames);
        let seconds = self.pending_frames / sample_rate;
        self.pending_frames %= sample_rate;
        (seconds > 0).then(|| (voice_id.clone(), seconds as u64))
    }
}

/// Запас на джиттер, одинаковый для всех источников (относительная задержка не меняется).
const JITTER_MS: f32 = 20.0;
/// Максимум накопленного звука в буфере источника
/// (~4 с при 48 кГц стерео или ~2 с при 96 кГц).
const MAX_BUF_SAMPLES: usize = 384_000;

// ───────────────────────────── Источник ─────────────────────────────

pub struct Source {
    buf: Mutex<VecDeque<f32>>,
    volume: AtomicU32,
    delay_ms: AtomicU32,
    enabled: AtomicBool,
    primed: AtomicBool,
    /// Дробная позиция чтения между вызовами (адаптивная подстройка скорости).
    phase: AtomicU32,
    peak: AtomicU32,
    /// Настройки обработки микрофона (для приложений не используются).
    pub params: Mutex<MicParams>,
    params_ver: AtomicU64,
    /// Выбранный голос (None — смена голоса выключена)
    voice: Mutex<Option<VoiceCfg>>,
    voice_ver: AtomicU64,
    /// Модель ИИ-голоса и её активные параметры.
    ai_voice: Mutex<Option<crate::ai_models::AiVoiceConfig>>,
    ai_voice_ver: AtomicU64,
    /// RVC-модель загружена и готова принимать звук из микрофонного callback.
    #[cfg(any(target_os = "linux", windows))]
    ai_ready: AtomicBool,
    #[cfg(any(target_os = "linux", windows))]
    ai_status: Mutex<String>,
    /// Текущее сжатие компрессора, дБ (биты f32)
    comp_gr: AtomicU32,
    pub vad: AtomicU32,
    pub status: Mutex<String>,
}

impl Source {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            buf: Mutex::new(VecDeque::new()),
            volume: AtomicU32::new(1.0f32.to_bits()),
            delay_ms: AtomicU32::new(0.0f32.to_bits()),
            enabled: AtomicBool::new(true),
            primed: AtomicBool::new(false),
            phase: AtomicU32::new(0),
            peak: AtomicU32::new(0),
            params: Mutex::new(MicParams::default()),
            params_ver: AtomicU64::new(0),
            voice: Mutex::new(None),
            voice_ver: AtomicU64::new(0),
            ai_voice: Mutex::new(None),
            ai_voice_ver: AtomicU64::new(0),
            #[cfg(any(target_os = "linux", windows))]
            ai_ready: AtomicBool::new(false),
            #[cfg(any(target_os = "linux", windows))]
            ai_status: Mutex::new("ИИ-голос выключен".into()),
            comp_gr: AtomicU32::new(0),
            vad: AtomicU32::new(0),
            status: Mutex::new(String::new()),
        })
    }

    /// Новые настройки обработки: применятся в аудиопотоке на следующем буфере.
    pub fn set_params(&self, p: MicParams) {
        let mut cur = self.params.lock().unwrap();
        if *cur != p {
            *cur = p;
            self.params_ver.fetch_add(1, Relaxed);
        }
    }

    /// Включить голос (или выключить, если None): применится в аудиопотоке на следующем буфере.
    pub fn set_voice(&self, v: Option<VoiceCfg>) {
        let mut cur = self.voice.lock().unwrap();
        if *cur != v {
            *cur = v;
            self.voice_ver.fetch_add(1, Relaxed);
        }
    }

    /// Включить или выключить ИИ-преобразование микрофона.
    pub fn set_ai_voice(&self, v: Option<crate::ai_models::AiVoiceConfig>) {
        let mut cur = self.ai_voice.lock().unwrap();
        if *cur != v {
            *cur = v;
            self.ai_voice_ver.fetch_add(1, Relaxed);
            #[cfg(any(target_os = "linux", windows))]
            {
                *self.ai_status.lock().unwrap() = if cur.is_some() {
                    "ИИ-голос запускается".into()
                } else {
                    "ИИ-голос выключен".into()
                };
            }
        }
    }

    pub fn ai_voice_config(&self) -> Option<crate::ai_models::AiVoiceConfig> {
        self.ai_voice.lock().unwrap().clone()
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn ai_voice_revision(&self) -> u64 {
        self.ai_voice_ver.load(Relaxed)
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn ai_ready(&self) -> bool {
        self.ai_ready.load(Relaxed)
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn set_ai_ready(&self, ready: bool) {
        self.ai_ready.store(ready, Relaxed);
    }

    #[cfg(any(target_os = "linux", windows))]
    pub fn ai_status(&self) -> String {
        self.ai_status.lock().unwrap().clone()
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn set_ai_status(&self, status: impl Into<String>) {
        *self.ai_status.lock().unwrap() = status.into();
    }

    /// Сжатие компрессора сейчас, дБ.
    pub fn comp_gr_db(&self) -> f32 {
        f32::from_bits(self.comp_gr.load(Relaxed))
    }

    pub fn set(&self, volume: f32, delay_ms: f32, enabled: bool) {
        let old = f32::from_bits(self.delay_ms.load(Relaxed));
        self.volume.store(volume.to_bits(), Relaxed);
        self.delay_ms.store(delay_ms.to_bits(), Relaxed);
        let was_enabled = self.enabled.swap(enabled, Relaxed);
        if enabled && !was_enabled {
            // источник включили снова: старые недоигранные отсчёты не должны «выстрелить» в эфир
            self.buf.lock().unwrap().clear();
            self.primed.store(false, Relaxed);
        }
        if (old - delay_ms).abs() > 0.5 {
            // новая задержка применится после повторного наполнения буфера
            self.primed.store(false, Relaxed);
        }
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.peak.load(Relaxed))
    }

    pub fn vad_level(&self) -> f32 {
        f32::from_bits(self.vad.load(Relaxed))
    }

    /// Положить стерео-сэмплы (interleaved) на частоте устройства вывода.
    pub fn push(&self, samples: &[f32]) {
        let mut b = self.buf.lock().unwrap();
        b.extend(samples.iter().copied());
        if b.len() > MAX_BUF_SAMPLES {
            let extra = b.len() - MAX_BUF_SAMPLES;
            b.drain(..extra);
        }
    }

    #[cfg(test)]
    pub(crate) fn buffered_sample_count(&self) -> usize {
        self.buf.lock().unwrap().len()
    }

    /// Домешать источник в `out` (стерео interleaved).
    fn mix_into(&self, out: &mut [f32], rate: u32) {
        let vol = if self.enabled.load(Relaxed) {
            f32::from_bits(self.volume.load(Relaxed))
        } else {
            0.0
        };
        let delay = f32::from_bits(self.delay_ms.load(Relaxed));
        let target = ((delay + JITTER_MS) * rate as f32 / 1000.0) as usize * 2;
        let mut b = self.buf.lock().unwrap();
        let mut pk = 0.0f32;
        // ИИ-голос приходит готовыми секундными блоками, поэтому для него
        // нужен запас побольше. Иначе первый же блок почти целиком
        // отбрасывался бы порогом в 250 мс и голос звучал обрывками.
        let ai_only = self.ai_ready();
        let hard_ms = if ai_only { 1800.0 } else { 250.0 };

        if !self.primed.load(Relaxed) && b.len() >= target {
            self.primed.store(true, Relaxed);
            self.phase.store(0f32.to_bits(), Relaxed);
        }
        if self.primed.load(Relaxed) {
            // Накопилось слишком много (например, после паузы): отбрасываем лишнее разом. Редкий случай.
            let hard = target + (hard_ms * rate as f32 / 1000.0) as usize * 2;
            if b.len() > hard {
                let mut drop = b.len() - target;
                drop -= drop % 2;
                b.drain(..drop);
                self.phase.store(0f32.to_bits(), Relaxed);
            }
            // Дрейф часов: читаем чуть быстрее или медленнее (до ±1 %), чтобы буфер плавно держался у цели.
            let frames = out.len() / 2;
            let mut phase = f32::from_bits(self.phase.load(Relaxed));
            let ratio = if ai_only {
                1.0
            } else {
                drift_ratio(b.len(), target, rate)
            };
            let ok = read_adaptive(&mut b, frames, ratio, &mut phase, |k, l, r| {
                let (l, r) = (l * vol, r * vol);
                out[2 * k] += l;
                out[2 * k + 1] += r;
                pk = pk.max(l.abs()).max(r.abs());
            });
            if ok {
                self.phase.store(phase.to_bits(), Relaxed);
            } else {
                // буфер опустел: доигрываем остаток и ждём наполнения
                let n = out.len().min(b.len());
                for o in out.iter_mut().take(n) {
                    let v = b.pop_front().unwrap_or(0.0) * vol;
                    *o += v;
                    pk = pk.max(v.abs());
                }
                self.primed.store(false, Relaxed);
            }
        }
        let old = f32::from_bits(self.peak.load(Relaxed));
        self.peak.store(pk.max(old * 0.9).to_bits(), Relaxed);
    }
}

/// Во сколько раз читать буфер быстрее номинала, чтобы его заполненность плавно вернулась к `target`.
/// Ограничено ±1 %: на слух незаметно, зато нет щелчков от отбрасывания отсчётов.
fn drift_ratio(len_samples: usize, target: usize, rate: u32) -> f32 {
    let excess_frames = (len_samples as f32 - target as f32) / 2.0;
    1.0 + (excess_frames / rate as f32).clamp(-0.01, 0.01)
}

/// Прочитать `frames` стерео-кадров из буфера с линейной интерполяцией и шагом `ratio`.
/// `phase` — дробная позиция, переносится между вызовами. false, если данных не хватает (ничего не прочитано).
fn read_adaptive(
    b: &mut VecDeque<f32>,
    frames: usize,
    ratio: f32,
    phase: &mut f32,
    mut f: impl FnMut(usize, f32, f32),
) -> bool {
    let need = (*phase + frames as f32 * ratio).ceil() as usize + 2;
    if b.len() / 2 < need {
        return false;
    }
    let mut pos = *phase;
    for k in 0..frames {
        let i = pos as usize;
        let t = pos - i as f32;
        let (l0, r0) = (b[2 * i], b[2 * i + 1]);
        let (l1, r1) = (b[2 * i + 2], b[2 * i + 3]);
        f(k, l0 + (l1 - l0) * t, r0 + (r1 - r0) * t);
        pos += ratio;
    }
    let used = pos as usize;
    *phase = pos - used as f32;
    let n = (used * 2).min(b.len());
    b.drain(..n);
    true
}

// ───────────────────────────── Ресемплер ─────────────────────────────

pub(crate) struct Resampler {
    step: f64,
    pos: f64,
    /// Три предыдущих кадра (y0, y1, y2): интерполяция идёт между y1 и y2.
    h: [[f32; 2]; 3],
    pass: bool,
}

#[inline]
fn catmull(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let a = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
    let b = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c = -0.5 * y0 + 0.5 * y2;
    ((a * t + b) * t + c) * t + y1
}

impl Resampler {
    pub(crate) fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            step: in_rate as f64 / out_rate as f64,
            pos: 0.0,
            h: [[0.0; 2]; 3],
            pass: in_rate == out_rate,
        }
    }

    /// Ресемплинг стерео interleaved кубической интерполяцией (Catmull-Rom).
    pub(crate) fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.pass {
            out.extend_from_slice(input);
            return;
        }
        for fr in input.chunks_exact(2) {
            while self.pos < 1.0 {
                let t = self.pos as f32;
                for c in 0..2 {
                    out.push(catmull(self.h[0][c], self.h[1][c], self.h[2][c], fr[c], t));
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.h = [self.h[1], self.h[2], [fr[0], fr[1]]];
        }
    }
}

// ───────────────────────────── Общее состояние для GUI ─────────────────────────────

#[derive(Clone, Default)]
pub struct Info {
    pub in_devices: Vec<String>,
    pub out_devices: Vec<String>,
    pub active_mic: String,
    /// Номер записи в списке микрофонов, которая сейчас используется
    pub active_mic_idx: Option<usize>,
    pub out_status: String,
    pub monitor_status: String,
}

pub struct Shared {
    pub mic: Arc<Source>,
    /// (exe, источник) в порядке конфигурации
    pub apps: Mutex<Vec<(String, Arc<Source>)>>,
    pub info: Mutex<Info>,
    pub out_peak: AtomicU32,
    pub pad: Arc<crate::soundpad::Pad>,
    pub stats: Option<Arc<crate::year_stats::StatsRecorder>>,
    pub season_clock: Arc<crate::seasonal_time::SeasonClock>,
}

impl Shared {
    #[cfg(test)]
    pub fn new() -> Arc<Self> {
        Self::new_with_services(
            None,
            Arc::new(crate::seasonal_time::SeasonClock::local_only()),
        )
    }

    pub fn new_with_services(
        stats: Option<Arc<crate::year_stats::StatsRecorder>>,
        season_clock: Arc<crate::seasonal_time::SeasonClock>,
    ) -> Arc<Self> {
        Arc::new(Self {
            mic: Source::new(),
            apps: Mutex::new(Vec::new()),
            info: Mutex::new(Info::default()),
            out_peak: AtomicU32::new(0),
            pad: crate::soundpad::Pad::new_with_services(stats.clone(), season_clock.clone()),
            stats,
            season_clock,
        })
    }
    pub fn out_level(&self) -> f32 {
        f32::from_bits(self.out_peak.load(Relaxed))
    }
}

// ───────────────────────────── Прослушивание ─────────────────────────────

pub struct Monitor {
    buf: Mutex<VecDeque<f32>>,
    active: AtomicBool,
    rate: AtomicU32,
    volume: AtomicU32,
    primed: AtomicBool,
}

impl Monitor {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            buf: Mutex::new(VecDeque::new()),
            active: AtomicBool::new(false),
            rate: AtomicU32::new(0),
            volume: AtomicU32::new(0.7f32.to_bits()),
            primed: AtomicBool::new(false),
        })
    }

    fn push(&self, s: &[f32]) {
        let mut b = self.buf.lock().unwrap();
        b.extend(s.iter().copied());
        if b.len() > 96_000 {
            let extra = b.len() - 96_000;
            b.drain(..extra);
        }
    }
}

// ───────────────────────────── Захват процесса (WASAPI) ─────────────────────────────

struct Loopback {
    pid: u32,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Loopback {
    #[cfg(windows)]
    fn start(pid: u32, rate: u32, _exe: &str, src: Arc<Source>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (s2, d2) = (stop.clone(), done.clone());
        let handle = std::thread::spawn(move || {
            let _ = wasapi::initialize_mta();
            if let Err(e) = run_loopback(pid, rate, &src, &s2) {
                *src.status.lock().unwrap() = format!("ошибка захвата: {e}");
            }
            d2.store(true, Relaxed);
        });
        Self {
            pid,
            stop,
            done,
            handle: Some(handle),
        }
    }

    #[cfg(target_os = "linux")]
    fn start(pid: u32, rate: u32, exe: &str, src: Arc<Source>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (s2, d2) = (stop.clone(), done.clone());
        let exe = exe.to_owned();
        let handle = std::thread::spawn(move || {
            if let Err(e) = crate::pipewire_capture::run(pid, &exe, rate, src.clone(), s2) {
                *src.status.lock().unwrap() = format!("ошибка PipeWire: {e}");
            }
            d2.store(true, Relaxed);
        });
        Self {
            pid,
            stop,
            done,
            handle: Some(handle),
        }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
fn run_loopback(
    pid: u32,
    rate: u32,
    src: &Arc<Source>,
    stop: &Arc<AtomicBool>,
) -> Result<(), Box<dyn Error>> {
    use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

    let mut client = AudioClient::new_application_loopback_client(pid, true)?;
    let format = WaveFormat::new(32, 32, &SampleType::Float, rate as usize, 2, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 0,
    };
    client.initialize_client(&format, &Direction::Capture, &mode)?;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    *src.status.lock().unwrap() = format!("захват (PID {pid})");

    let mut raw: VecDeque<u8> = VecDeque::new();
    let mut samples: Vec<f32> = Vec::new();
    while !stop.load(Relaxed) {
        if event.wait_for_event(100).is_err() {
            continue; // таймаут: процесс сейчас ничего не играет
        }
        capture.read_from_device_to_deque(&mut raw)?;
        samples.clear();
        while raw.len() >= 8 {
            for _ in 0..2 {
                let b = [
                    raw.pop_front().unwrap_or(0),
                    raw.pop_front().unwrap_or(0),
                    raw.pop_front().unwrap_or(0),
                    raw.pop_front().unwrap_or(0),
                ];
                samples.push(f32::from_le_bytes(b));
            }
        }
        if !samples.is_empty() {
            src.push(&samples);
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

/// Корневой процесс с заданным именем (родитель которого — не такой же exe).
fn find_root(sys: &System, exe: &str) -> Option<u32> {
    let matched: Vec<_> = sys
        .processes()
        .iter()
        .filter(|(_, p)| {
            p.name().to_string_lossy().eq_ignore_ascii_case(exe)
                || p.exe()
                    .and_then(|path| path.file_name())
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(exe))
        })
        .collect();
    let ids: HashSet<Pid> = matched.iter().map(|(id, _)| **id).collect();
    matched
        .iter()
        .filter(|(_, p)| p.parent().map_or(true, |pp| !ids.contains(&pp)))
        .min_by_key(|(_, p)| p.start_time())
        .map(|(id, _)| id.as_u32())
}

// ───────────────────────────── cpal: вывод и микрофон ─────────────────────────────

fn find_dev<I: Iterator<Item = cpal::Device>>(
    it: Option<I>,
    pat: &str,
) -> Option<(cpal::Device, String)> {
    let p = pat.trim().to_lowercase();
    if p.is_empty() {
        return None;
    }
    for d in it? {
        if let Ok(n) = d.name() {
            if n.to_lowercase().contains(&p) {
                return Some((d, n));
            }
        }
    }
    None
}

/// Мягкий ограничитель: при большом усилении пики сжимаются плавно, а не режутся жёстко.
fn soft(x: f32) -> f32 {
    const K: f32 = 0.8;
    let a = x.abs();
    if a <= K {
        x
    } else {
        x.signum() * (K + (1.0 - K) * ((a - K) / (1.0 - K)).tanh())
    }
}

fn write_frame<T: SizedSample + FromSample<f32>>(frame: &mut [T], l: f32, r: f32) {
    if frame.len() == 1 {
        frame[0] = T::from_sample((l + r) * 0.5);
    } else {
        frame[0] = T::from_sample(l);
        frame[1] = T::from_sample(r);
        for x in frame[2..].iter_mut() {
            *x = T::from_sample(0.0f32);
        }
    }
}

fn build_out<T>(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    list: Arc<Mutex<Vec<Arc<Source>>>>,
    shared: Arc<Shared>,
    err: Arc<AtomicBool>,
    mon: Arc<Monitor>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = cfg.channels as usize;
    let rate = cfg.sample_rate.0;
    shared.pad.rate.store(rate, Relaxed);
    let mut mix: Vec<f32> = Vec::new();
    let mut mon_in: Vec<f32> = Vec::new();
    let mut mon_out: Vec<f32> = Vec::new();
    let mut rs = Resampler::new(rate, rate);
    let mut rs_rate = 0u32;
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _| {
            let frames = data.len() / ch;
            mix.clear();
            mix.resize(frames * 2, 0.0);
            {
                let l = list.lock().unwrap();
                for s in l.iter() {
                    s.mix_into(&mut mix, rate);
                }
            }
            shared.pad.mix_into(&mut mix);
            let monitoring = mon.active.load(Relaxed);
            mon_in.clear();
            let mut pk = 0.0f32;
            for (i, frame) in data.chunks_mut(ch).enumerate() {
                let l = soft(mix[2 * i]);
                let r = soft(mix[2 * i + 1]);
                pk = pk.max(l.abs()).max(r.abs());
                write_frame(frame, l, r);
                if monitoring {
                    mon_in.push(l);
                    mon_in.push(r);
                }
            }
            if monitoring {
                let mr = mon.rate.load(Relaxed);
                if mr != 0 {
                    if mr != rs_rate {
                        rs = Resampler::new(rate, mr);
                        rs_rate = mr;
                    }
                    mon_out.clear();
                    rs.process(&mon_in, &mut mon_out);
                    mon.push(&mon_out);
                }
            }
            let old = f32::from_bits(shared.out_peak.load(Relaxed));
            shared.out_peak.store(pk.max(old * 0.9).to_bits(), Relaxed);
        },
        move |_e| err.store(true, Relaxed),
        None,
    )
}

/// Поток прослушивания: проигрывает копию итогового микса в выбранном устройстве.
fn build_mon<T>(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    mon: Arc<Monitor>,
    err: Arc<AtomicBool>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = cfg.channels as usize;
    let rate32 = cfg.sample_rate.0;
    let rate = rate32 as usize;
    let target = rate * 30 / 1000 * 2;
    let hard = rate * 250 / 1000 * 2;
    let mut phase = 0.0f32;
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _| {
            let vol = f32::from_bits(mon.volume.load(Relaxed));
            let mut b = mon.buf.lock().unwrap();
            let mut primed = mon.primed.load(Relaxed);
            if !primed && b.len() >= target {
                primed = true;
                phase = 0.0;
            }
            if primed && b.len() > hard {
                let mut drop = b.len() - target;
                drop -= drop % 2;
                b.drain(..drop);
                phase = 0.0;
            }
            let frames = data.len() / ch;
            let mut ok = false;
            if primed {
                let ratio = drift_ratio(b.len(), target, rate32);
                ok = read_adaptive(&mut b, frames, ratio, &mut phase, |k, l, r| {
                    write_frame(
                        &mut data[k * ch..(k + 1) * ch],
                        soft(l * vol),
                        soft(r * vol),
                    );
                });
            }
            if !ok {
                primed = false;
                for frame in data.chunks_mut(ch) {
                    write_frame(frame, 0.0, 0.0);
                }
            }
            mon.primed.store(primed, Relaxed);
        },
        move |_e| err.store(true, Relaxed),
        None,
    )
}

const DN_RATE: u32 = 48_000;
const DN_FRAME: usize = 480; // 10 мс при 48 кГц — размер кадра RNNoise

fn build_in<T>(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    out_rate: u32,
    src: Arc<Source>,
    err: Arc<AtomicBool>,
    stats: Option<Arc<crate::year_stats::StatsRecorder>>,
    season_clock: Arc<crate::seasonal_time::SeasonClock>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    // микрофон → 48 кГц → фильтры → (шумоподавление) → эквалайзер/гейт/компрессор → частота устройства вывода
    let mut rs_in = Resampler::new(cfg.sample_rate.0, DN_RATE);
    let mut rs_out = Resampler::new(DN_RATE, out_rate);
    let mut dn = nnnoiseless::DenoiseState::new();
    let mut dn2 = nnnoiseless::DenoiseState::new(); // второй проход («усиленное» шумоподавление)
    let mut dsp = MicDsp::new();
    let mut params = src.params.lock().unwrap().clone();
    dsp.update(&params);
    let mut ver_seen = src.params_ver.load(Relaxed);
    let mut voice_fx = VoiceFx::new();
    let mut voice_ver_seen = src.voice_ver.load(Relaxed);
    let mut ai_voice_ver_seen = src.ai_voice_ver.load(Relaxed);
    let mut ai_voice = src.ai_voice_config();
    #[cfg(any(target_os = "linux", windows))]
    let ai_tx = crate::ai_voice::spawn_worker(src.clone(), out_rate);
    let mut voice_on = false;
    let mut voice_usage = VoiceUsageClock::default();
    if let Some(v) = src.voice.lock().unwrap().as_ref() {
        voice_fx.update(v);
        voice_on = true;
        voice_usage.select_voice(Some(v.id.clone()));
    }
    let voice_sample_rate = cfg.sample_rate.0 as usize;
    // Выделяем типичный запас до запуска callback, чтобы не аллоцировать
    // на каждом аудиобуфере.
    let scratch = |rate: u32| Vec::<f32>::with_capacity(rate as usize / 5 + DN_FRAME * 2);
    let mut stereo = scratch(cfg.sample_rate.0);
    let mut s48 = scratch(DN_RATE);
    let mut proc = scratch(DN_RATE);
    let mut out = scratch(out_rate);
    let mut pend: Vec<f32> = Vec::with_capacity(DN_FRAME * 4); // моно, 48 кГц
    let mut frame_out = [0.0f32; DN_FRAME];
    let mut frame2 = [0.0f32; DN_FRAME];
    let mut gain = 1.0f32;
    let mut hold_left = 0i32;
    dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let v = src.params_ver.load(Relaxed);
            if v != ver_seen {
                ver_seen = v;
                params = src.params.lock().unwrap().clone();
                dsp.update(&params);
            }

            let vv = src.voice_ver.load(Relaxed);
            if vv != voice_ver_seen {
                voice_ver_seen = vv;
                let voice = src.voice.lock().unwrap();
                if let Some(v) = voice.as_ref() {
                    if !voice_on {
                        voice_fx.clear_history();
                    }
                    voice_fx.update(v);
                }
                voice_on = voice.is_some();
                let next_voice_id = voice.as_ref().map(|voice| voice.id.clone());
                voice_usage.select_voice(next_voice_id);
            }

            let av = src.ai_voice_ver.load(Relaxed);
            if av != ai_voice_ver_seen {
                ai_voice_ver_seen = av;
                ai_voice = src.ai_voice_config();
                #[cfg(any(target_os = "linux", windows))]
                if ai_voice.is_none() {
                    ai_tx.disable(av);
                }
            }

            stereo.clear();
            for fr in data.chunks(ch) {
                let l = f32::from_sample(fr[0]);
                let r = if ch > 1 { f32::from_sample(fr[1]) } else { l };
                stereo.push(l);
                stereo.push(r);
            }
            s48.clear();
            rs_in.process(&stereo, &mut s48);
            dsp.pre(&mut s48);

            proc.clear();
            if params.denoise_on {
                let amt = params.denoise_amount.clamp(0.0, 1.0);
                for fr in s48.chunks_exact(2) {
                    pend.push((fr[0] + fr[1]) * 0.5 * 32768.0);
                }
                let gate_on = params.gate_on;
                let thr = params.gate_threshold;
                let hold_frames = (params.gate_hold_ms / 10.0).round() as i32;
                let floor = 10f32.powf(-params.gate_depth_db / 20.0);
                let g_attack = smooth_coef(params.gate_attack_ms);
                let g_release = smooth_coef(params.gate_release_ms);
                let strong = params.denoise_strong;
                while pend.len() >= DN_FRAME {
                    let vad = dn.process_frame(&mut frame_out, &pend[..DN_FRAME]);
                    src.vad.store(vad.to_bits(), Relaxed);
                    if strong {
                        dn2.process_frame(&mut frame2, &frame_out);
                    }
                    let target = if gate_on {
                        if vad >= thr {
                            hold_left = hold_frames;
                        } else if hold_left > 0 {
                            hold_left -= 1;
                        }
                        if vad >= thr || hold_left > 0 {
                            1.0
                        } else {
                            floor
                        }
                    } else {
                        1.0
                    };
                    for i in 0..DN_FRAME {
                        let coef = if target > gain { g_attack } else { g_release };
                        gain += (target - gain) * coef;
                        let dry = pend[i] / 32768.0;
                        let wet = (if strong { frame2[i] } else { frame_out[i] }) / 32768.0;
                        let v = (dry * (1.0 - amt) + wet * amt) * gain;
                        proc.push(v);
                        proc.push(v);
                    }
                    pend.drain(..DN_FRAME);
                }
            } else {
                pend.clear();
                src.vad.store(0, Relaxed);
                proc.extend_from_slice(&s48);
            }

            dsp.post(&mut proc);
            src.comp_gr.store(dsp.gr_db.to_bits(), Relaxed);
            if let Some(_config) = ai_voice.as_ref() {
                #[cfg(any(target_os = "linux", windows))]
                {
                    if src.ai_ready() {
                        ai_tx.push(ai_voice_ver_seen, _config.clone(), &proc);
                        return;
                    }
                    // While the model loads (or after a load error) keep the
                    // dry microphone path alive and let the worker know which
                    // config should be loaded.
                    ai_tx.ensure_config(ai_voice_ver_seen, _config.clone());
                }
            }
            if voice_on {
                voice_fx.process(&mut proc);
                if let Some(stats) = stats.as_ref() {
                    if let Some((id, seconds)) =
                        voice_usage.add_processed_frames(data.len() / ch, voice_sample_rate)
                    {
                        stats.record_voice_processed(
                            id,
                            seconds,
                            season_clock.current_moment().year,
                        );
                    }
                }
            }

            out.clear();
            rs_out.process(&proc, &mut out);
            src.push(&out);
        },
        move |_e| err.store(true, Relaxed),
        None,
    )
}

struct OutRt {
    _stream: Stream,
    name: String,
    rate: u32,
}

struct MicRt {
    _stream: Stream,
    /// Имя устройства
    name: String,
    /// Часть имени из списка микрофонов, по которой устройство выбрано
    pat: String,
}

struct AppRt {
    exe: String,
    src: Arc<Source>,
    lb: Option<Loopback>,
    retry_after: Instant,
}

// ───────────────────────────── Движок ─────────────────────────────

struct Engine {
    cfg: Config,
    shared: Arc<Shared>,
    mix_list: Arc<Mutex<Vec<Arc<Source>>>>,
    out: Option<OutRt>,
    mic: Option<MicRt>,
    apps: Vec<AppRt>,
    out_err: Arc<AtomicBool>,
    mic_err: Arc<AtomicBool>,
    sys: System,
    mon: Arc<Monitor>,
    mon_out: Option<OutRt>,
    mon_err: Arc<AtomicBool>,
    last_scan: Option<Instant>,
    scan_now: bool,
    last_proc: Option<Instant>,
}

pub fn spawn(shared: Arc<Shared>, cfg: Config) -> Sender<Config> {
    let (tx, rx) = mpsc::channel::<Config>();
    std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || {
            let mut e = Engine::new(shared, cfg);
            e.tick();
            loop {
                match rx.recv_timeout(Duration::from_millis(1000)) {
                    Ok(mut c) => {
                        while let Ok(n) = rx.try_recv() {
                            c = n;
                        }
                        e.apply(c);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                e.tick();
            }
        })
        .expect("не удалось запустить поток движка");
    tx
}

impl Engine {
    fn new(shared: Arc<Shared>, cfg: Config) -> Self {
        let mut e = Self {
            cfg: cfg.clone(),
            shared,
            mix_list: Arc::new(Mutex::new(Vec::new())),
            out: None,
            mic: None,
            apps: Vec::new(),
            out_err: Arc::new(AtomicBool::new(false)),
            mic_err: Arc::new(AtomicBool::new(false)),
            sys: System::new(),
            mon: Monitor::new(),
            mon_out: None,
            mon_err: Arc::new(AtomicBool::new(false)),
            last_scan: None,
            scan_now: true,
            last_proc: None,
        };
        e.apply(cfg);
        e
    }

    fn apply(&mut self, cfg: Config) {
        let previous_voice_id = self
            .cfg
            .voice_enabled
            .then(|| self.cfg.voice_active.clone());
        self.shared.pad.set_master(cfg.pad_volume);
        let voice = if cfg.voice_enabled {
            cfg.voices
                .iter()
                .find(|v| v.id == cfg.voice_active)
                .cloned()
        } else {
            None
        };
        if let Some(active_voice) = voice.as_ref() {
            if previous_voice_id.as_deref() != Some(active_voice.id.as_str()) {
                if let Some(stats) = self.shared.stats.as_ref() {
                    stats.record_voice_activated(
                        active_voice.id.clone(),
                        self.shared.season_clock.current_moment().year,
                    );
                }
            }
        }
        self.shared.mic.set_voice(voice);
        let ai_voice = if cfg.ai_voice_enabled && !cfg.ai_voice_model.is_empty() {
            let preset = cfg.ai_model_presets.iter().find(|preset| {
                preset.id == cfg.ai_voice_preset && preset.model_id == cfg.ai_voice_model
            });
            let settings = preset
                .map(|preset| preset.settings.clone())
                .unwrap_or_default();
            Some(crate::ai_models::AiVoiceConfig {
                model_dir: cfg.ai_models_path().join(&cfg.ai_voice_model),
                pitch_shift: settings.pitch_shift.round() as i32,
                speaker_id: settings.speaker_id as usize,
                rms_mix_rate: settings.rms_mix_rate,
            })
        } else {
            None
        };
        self.shared.mic.set_ai_voice(ai_voice);

        self.apps
            .retain(|a| cfg.apps.iter().any(|c| c.exe.eq_ignore_ascii_case(&a.exe)));
        for c in &cfg.apps {
            if let Some(rt) = self
                .apps
                .iter_mut()
                .find(|a| a.exe.eq_ignore_ascii_case(&c.exe))
            {
                rt.src.set(c.volume, c.delay_ms, c.enabled);
            } else {
                let src = Source::new();
                src.set(c.volume, c.delay_ms, c.enabled);
                self.apps.push(AppRt {
                    exe: c.exe.clone(),
                    src,
                    lb: None,
                    retry_after: Instant::now(),
                });
            }
        }

        let ordered: Vec<(String, Arc<Source>)> = cfg
            .apps
            .iter()
            .filter_map(|c| {
                self.apps
                    .iter()
                    .find(|a| a.exe.eq_ignore_ascii_case(&c.exe))
                    .map(|a| (c.exe.clone(), a.src.clone()))
            })
            .collect();
        let mut list = vec![self.shared.mic.clone()];
        list.extend(ordered.iter().map(|(_, s)| s.clone()));
        *self.mix_list.lock().unwrap() = list;
        *self.shared.apps.lock().unwrap() = ordered;

        self.cfg = cfg;
        self.push_mic_params();
        self.scan_now = true;
    }

    /// Передать аудиопотоку настройки того микрофона, который сейчас используется.
    fn push_mic_params(&self) {
        let idx = self
            .mic
            .as_ref()
            .and_then(|m| self.cfg.mics.iter().position(|c| c.name == m.pat));
        let mc = idx
            .and_then(|i| self.cfg.mics.get(i))
            .or_else(|| self.cfg.mics.iter().find(|m| m.enabled))
            .or_else(|| self.cfg.mics.first());
        if let Some(mc) = mc {
            self.shared.mic.set(mc.volume, mc.delay_ms, !mc.muted);
            self.shared.mic.set_params(MicParams::from(mc));
        }
        self.shared.info.lock().unwrap().active_mic_idx =
            if self.mic.is_some() { idx } else { None };
    }

    fn drop_inputs(&mut self) {
        self.mic = None;
        for a in self.apps.iter_mut() {
            a.lb = None;
        }
    }

    fn tick(&mut self) {
        // Перечисление устройств в WASAPI дорогое и со временем раздувает память, поэтому когда всё работает,
        // устройства опрашиваются редко (раз в 15 с), а при проблемах или после смены настроек — сразу.
        let errors =
            self.out_err.load(Relaxed) || self.mic_err.load(Relaxed) || self.mon_err.load(Relaxed);
        let healthy = !self.cfg.running
            || (self.out.is_some()
                && self.mic.is_some()
                && (!self.cfg.monitor_on || self.mon_out.is_some()));
        let interval = Duration::from_secs(if healthy { 15 } else { 3 });
        let due = self.last_scan.map_or(true, |t| t.elapsed() >= interval);
        if !(self.scan_now || errors || due) {
            if let Some(rate) = self.out.as_ref().map(|o| o.rate) {
                self.ensure_apps(rate);
            }
            return;
        }
        self.scan_now = false;
        self.last_scan = Some(Instant::now());

        let host = cpal::default_host();
        {
            let ins: Vec<String> = host
                .input_devices()
                .map(|it| it.filter_map(|d| d.name().ok()).collect())
                .unwrap_or_default();
            let outs: Vec<String> = host
                .output_devices()
                .map(|it| it.filter_map(|d| d.name().ok()).collect())
                .unwrap_or_default();
            let mut info = self.shared.info.lock().unwrap();
            info.in_devices = ins;
            info.out_devices = outs;
        }

        if !self.cfg.running {
            self.drop_inputs();
            self.out = None;
            self.shared.pad.rate.store(0, Relaxed);
            self.stop_monitor();
            let mut info = self.shared.info.lock().unwrap();
            info.out_status = "Остановлено".into();
            info.monitor_status.clear();
            info.active_mic.clear();
            info.active_mic_idx = None;
            return;
        }

        self.ensure_output(&host);
        if self.out.is_none() {
            self.shared.pad.rate.store(0, Relaxed);
        }
        let Some(rate) = self.out.as_ref().map(|o| o.rate) else {
            self.stop_monitor();
            return;
        };
        self.ensure_mic(&host, rate);
        self.ensure_apps(rate);
        self.ensure_monitor(&host);
    }

    fn set_mon_status(&self, s: String) {
        self.shared.info.lock().unwrap().monitor_status = s;
    }

    fn stop_monitor(&mut self) {
        self.mon.active.store(false, Relaxed);
        self.mon.rate.store(0, Relaxed);
        self.mon.primed.store(false, Relaxed);
        self.mon.buf.lock().unwrap().clear();
        self.mon_out = None;
    }

    fn ensure_monitor(&mut self, host: &cpal::Host) {
        if self.mon_err.swap(false, Relaxed) {
            self.stop_monitor();
        }
        if !self.cfg.monitor_on {
            self.stop_monitor();
            self.set_mon_status(String::new());
            return;
        }
        self.mon
            .volume
            .store(self.cfg.monitor_volume.to_bits(), Relaxed);
        if self.cfg.monitor_device.trim().is_empty() {
            self.stop_monitor();
            self.set_mon_status("Выберите устройство для прослушивания".into());
            return;
        }
        let Some((dev, name)) = find_dev(host.output_devices().ok(), &self.cfg.monitor_device)
        else {
            self.stop_monitor();
            self.set_mon_status(format!(
                "Устройство «{}» не найдено",
                self.cfg.monitor_device
            ));
            return;
        };
        if self.out.as_ref().map(|o| o.name == name).unwrap_or(false) {
            self.stop_monitor();
            self.set_mon_status("Прослушивание совпадает с выходом — выберите наушники".into());
            return;
        }
        let same = self
            .mon_out
            .as_ref()
            .map(|o| o.name == name)
            .unwrap_or(false);
        if !same {
            self.stop_monitor();
            match self.build_monitor(&dev, &name) {
                Ok(o) => {
                    self.mon.rate.store(o.rate, Relaxed);
                    self.mon.active.store(true, Relaxed);
                    self.set_mon_status(format!("Слушаю: {} · {} Гц", o.name, o.rate));
                    self.mon_out = Some(o);
                }
                Err(e) => self.set_mon_status(format!("Ошибка прослушивания: {e}")),
            }
        }
    }

    fn build_monitor(&self, dev: &cpal::Device, name: &str) -> Result<OutRt, String> {
        let sup = dev.default_output_config().map_err(|e| e.to_string())?;
        let sc: StreamConfig = sup.config();
        let (m, f) = (self.mon.clone(), self.mon_err.clone());
        let stream = match sup.sample_format() {
            SampleFormat::F32 => build_mon::<f32>(dev, &sc, m, f),
            SampleFormat::I16 => build_mon::<i16>(dev, &sc, m, f),
            SampleFormat::I32 => build_mon::<i32>(dev, &sc, m, f),
            SampleFormat::U16 => build_mon::<u16>(dev, &sc, m, f),
            other => return Err(format!("формат {other:?} не поддерживается")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(OutRt {
            _stream: stream,
            name: name.to_string(),
            rate: sc.sample_rate.0,
        })
    }

    fn set_out_status(&self, s: String) {
        self.shared.info.lock().unwrap().out_status = s;
    }

    fn ensure_output(&mut self, host: &cpal::Host) {
        if self.out_err.swap(false, Relaxed) {
            self.drop_inputs();
            self.out = None;
        }
        let want = find_dev(host.output_devices().ok(), &self.cfg.output);
        match want {
            None => {
                if self.out.is_some() {
                    self.drop_inputs();
                    self.out = None;
                }
                self.set_out_status(format!(
                    "Устройство вывода «{}» не найдено",
                    self.cfg.output
                ));
            }
            Some((dev, name)) => {
                let same = self.out.as_ref().map(|o| o.name == name).unwrap_or(false);
                if !same {
                    self.drop_inputs();
                    self.out = None;
                    match self.build_output(&dev, &name) {
                        Ok(o) => {
                            self.set_out_status(format!("Вывод: {} · {} Гц", o.name, o.rate));
                            self.out = Some(o);
                        }
                        Err(e) => self.set_out_status(format!("Ошибка вывода: {e}")),
                    }
                }
            }
        }
    }

    fn build_output(&self, dev: &cpal::Device, name: &str) -> Result<OutRt, String> {
        let sup = dev.default_output_config().map_err(|e| e.to_string())?;
        let sc: StreamConfig = sup.config();
        let (l, s, f, m) = (
            self.mix_list.clone(),
            self.shared.clone(),
            self.out_err.clone(),
            self.mon.clone(),
        );
        let stream = match sup.sample_format() {
            SampleFormat::F32 => build_out::<f32>(dev, &sc, l, s, f, m),
            SampleFormat::I16 => build_out::<i16>(dev, &sc, l, s, f, m),
            SampleFormat::I32 => build_out::<i32>(dev, &sc, l, s, f, m),
            SampleFormat::U16 => build_out::<u16>(dev, &sc, l, s, f, m),
            other => return Err(format!("формат {other:?} не поддерживается")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(OutRt {
            _stream: stream,
            name: name.to_string(),
            rate: sc.sample_rate.0,
        })
    }

    fn ensure_mic(&mut self, host: &cpal::Host, out_rate: u32) {
        if self.mic_err.swap(false, Relaxed) {
            self.mic = None;
        }
        let out_pat = self.cfg.output.trim().to_lowercase();
        // устройство, его имя и часть имени из списка (по ней находятся настройки микрофона)
        let mut want: Option<(cpal::Device, String, String)> = None;
        for m in self.cfg.mics.iter().filter(|m| m.enabled) {
            if m.name.trim().is_empty() {
                // запись «по умолчанию»: микрофон Windows, кроме кабеля вывода (чтобы не зациклить звук)
                if let Some(d) = host.default_input_device() {
                    if let Ok(n) = d.name() {
                        if out_pat.is_empty() || !n.to_lowercase().contains(&out_pat) {
                            want = Some((d, n, m.name.clone()));
                            break;
                        }
                    }
                }
            } else if let Some((d, n)) = find_dev(host.input_devices().ok(), &m.name) {
                want = Some((d, n, m.name.clone()));
                break;
            }
        }
        match want {
            None => {
                self.mic = None;
                *self.shared.mic.status.lock().unwrap() = "микрофон не найден".into();
                self.shared.info.lock().unwrap().active_mic.clear();
            }
            Some((dev, name, pat)) => {
                let same = self.mic.as_ref().map(|m| m.name == name).unwrap_or(false);
                if !same {
                    self.mic = None;
                    match start_mic(
                        &dev,
                        &name,
                        &pat,
                        out_rate,
                        self.shared.mic.clone(),
                        self.mic_err.clone(),
                        self.shared.stats.clone(),
                        self.shared.season_clock.clone(),
                    ) {
                        Ok(m) => {
                            *self.shared.mic.status.lock().unwrap() =
                                format!("активен: {}", m.name);
                            self.shared.info.lock().unwrap().active_mic = m.name.clone();
                            self.mic = Some(m);
                        }
                        Err(e) => {
                            *self.shared.mic.status.lock().unwrap() = format!("ошибка: {e}");
                            self.shared.info.lock().unwrap().active_mic.clear();
                        }
                    }
                } else if let Some(m) = self.mic.as_mut() {
                    m.pat = pat;
                }
            }
        }
        self.push_mic_params();
    }

    fn ensure_apps(&mut self, rate: u32) {
        if self
            .last_proc
            .map_or(true, |t| t.elapsed() >= Duration::from_secs(2))
        {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            self.last_proc = Some(Instant::now());
        }
        for a in self.apps.iter_mut() {
            let enabled = self
                .cfg
                .apps
                .iter()
                .find(|c| c.exe.eq_ignore_ascii_case(&a.exe))
                .map(|c| c.enabled)
                .unwrap_or(false);

            if let Some(lb) = &a.lb {
                let gone = self.sys.process(Pid::from_u32(lb.pid)).is_none();
                if lb.done.load(Relaxed) || gone || !enabled {
                    a.lb = None;
                }
            }
            if !enabled {
                *a.src.status.lock().unwrap() = "выключено".into();
                continue;
            }
            if a.lb.is_none() {
                match find_root(&self.sys, &a.exe) {
                    None => *a.src.status.lock().unwrap() = "ждёт запуска".into(),
                    Some(pid) => {
                        if Instant::now() >= a.retry_after {
                            *a.src.status.lock().unwrap() = format!("запуск захвата (PID {pid})");
                            a.lb = Some(Loopback::start(pid, rate, &a.exe, a.src.clone()));
                            a.retry_after = Instant::now() + Duration::from_secs(3);
                        }
                    }
                }
            }
        }
    }
}

fn start_mic(
    dev: &cpal::Device,
    name: &str,
    pat: &str,
    out_rate: u32,
    src: Arc<Source>,
    err: Arc<AtomicBool>,
    stats: Option<Arc<crate::year_stats::StatsRecorder>>,
    season_clock: Arc<crate::seasonal_time::SeasonClock>,
) -> Result<MicRt, String> {
    let sup = dev.default_input_config().map_err(|e| e.to_string())?;
    let sc: StreamConfig = sup.config();
    let stream = match sup.sample_format() {
        SampleFormat::F32 => build_in::<f32>(
            dev,
            &sc,
            out_rate,
            src,
            err,
            stats.clone(),
            season_clock.clone(),
        ),
        SampleFormat::I16 => build_in::<i16>(
            dev,
            &sc,
            out_rate,
            src,
            err,
            stats.clone(),
            season_clock.clone(),
        ),
        SampleFormat::I32 => build_in::<i32>(
            dev,
            &sc,
            out_rate,
            src,
            err,
            stats.clone(),
            season_clock.clone(),
        ),
        SampleFormat::U16 => build_in::<u16>(dev, &sc, out_rate, src, err, stats, season_clock),
        other => return Err(format!("формат {other:?} не поддерживается")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(MicRt {
        _stream: stream,
        name: name.to_string(),
        pat: pat.to_string(),
    })
}
