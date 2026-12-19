//! Soundpad: проигрывание звуков (mp3, wav, ogg, flac, m4a/aac) прямо в итоговый микс.
//! Файлы декодируются заранее в стерео на частоте устройства вывода и кэшируются в памяти
//! в виде 16-битных отсчётов (вдвое компактнее f32).

use crate::engine::Resampler;
use crate::seasonal_time::SeasonClock;
use crate::year_stats::StatsRecorder;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Максимальная длина одного звука (дальше обрезается), чтобы не занимать много памяти.
const MAX_SECONDS: usize = 120;
/// Предел памяти под кэш декодированных звуков (самые давно не игравшие выгружаются).
const CACHE_BUDGET_BYTES: usize = 192 * 1024 * 1024;
/// Декодирование по одному файлу за раз, чтобы не раздувать память пиками.
static DECODE_LOCK: Mutex<()> = Mutex::new(());
/// Максимум одновременно играющих звуков.
const MAX_VOICES: usize = 16;

pub const EXTENSIONS: [&str; 6] = ["mp3", "wav", "ogg", "flac", "m4a", "aac"];

type Pcm = Arc<Vec<i16>>;
type Key = (String, u32);

struct Voice {
    data: Pcm,
    pos: usize,
    vol: f32,
    looped: bool,
    path: String,
    /// Звук «поверх»: его не останавливают звуки, запущенные в режиме «останавливает другие».
    layer: bool,
}

struct CacheEntry {
    data: Pcm,
    used: u64,
}

pub struct Pad {
    voices: Mutex<Vec<Voice>>,
    cache: Mutex<HashMap<Key, CacheEntry>>,
    /// Файлы, которые уже стоят в очереди на предзагрузку (чтобы не декодировать один и тот же дважды).
    pending: Mutex<HashSet<Key>>,
    clock: AtomicU64,
    /// Частота устройства вывода (0 — вывод не работает).
    pub rate: AtomicU32,
    master: AtomicU32,
    pub status: Mutex<String>,
    stats: Option<Arc<StatsRecorder>>,
    season_clock: Arc<SeasonClock>,
}

impl Pad {
    #[cfg(test)]
    pub fn new_with_stats(stats: Option<Arc<StatsRecorder>>) -> Arc<Self> {
        Self::new_with_services(stats, Arc::new(SeasonClock::local_only()))
    }

    pub fn new_with_services(
        stats: Option<Arc<StatsRecorder>>,
        season_clock: Arc<SeasonClock>,
    ) -> Arc<Self> {
        Arc::new(Self {
            voices: Mutex::new(Vec::new()),
            cache: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashSet::new()),
            clock: AtomicU64::new(0),
            rate: AtomicU32::new(0),
            master: AtomicU32::new(1.0f32.to_bits()),
            status: Mutex::new(String::new()),
            stats,
            season_clock,
        })
    }

    pub fn set_master(&self, v: f32) {
        self.master.store(v.to_bits(), Relaxed);
    }

    pub fn playing(&self) -> usize {
        self.voices.lock().unwrap().len()
    }

    pub fn is_playing(&self, path: &str) -> bool {
        self.voices.lock().unwrap().iter().any(|v| v.path == path)
    }

    /// Один снимок на кадр. Если звук запущен несколько раз, показываем последний голос.
    pub fn playback_snapshot(&self) -> HashMap<String, f32> {
        self.voices
            .lock()
            .unwrap()
            .iter()
            .map(|v| {
                let progress = (v.pos as f32 / v.data.len().max(1) as f32).clamp(0.0, 1.0);
                (v.path.clone(), progress)
            })
            .collect()
    }

    pub fn set_playing_volume(&self, path: &str, volume: f32) {
        for voice in self
            .voices
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|v| v.path == path)
        {
            voice.vol = volume;
        }
    }

    pub fn stop_all(&self) {
        self.voices.lock().unwrap().clear();
    }

    pub fn stop(&self, path: &str) {
        self.voices.lock().unwrap().retain(|v| v.path != path);
    }

    /// Сколько памяти занимает кэш декодированных звуков, в байтах.
    pub fn cache_bytes(&self) -> usize {
        self.cache
            .lock()
            .unwrap()
            .values()
            .map(|e| e.data.len() * 2)
            .sum()
    }

    /// Очистить кэш (кроме звуков, которые играют прямо сейчас).
    pub fn clear_cache(&self) {
        self.cache
            .lock()
            .unwrap()
            .retain(|_, e| Arc::strong_count(&e.data) > 1);
    }

    fn cache_get(&self, key: &Key) -> Option<Pcm> {
        let mut c = self.cache.lock().unwrap();
        c.get_mut(key).map(|e| {
            e.used = self.clock.fetch_add(1, Relaxed);
            e.data.clone()
        })
    }

    fn insert_cache(&self, key: Key, data: Pcm) {
        let tick = self.clock.fetch_add(1, Relaxed);
        let mut c = self.cache.lock().unwrap();
        c.insert(key.clone(), CacheEntry { data, used: tick });
        let mut total: usize = c.values().map(|e| e.data.len() * 2).sum();
        while total > CACHE_BUDGET_BYTES {
            let victim = c
                .iter()
                .filter(|(k, e)| **k != key && Arc::strong_count(&e.data) == 1)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => {
                    if let Some(e) = c.remove(&k) {
                        total -= e.data.len() * 2;
                    }
                }
                None => break,
            }
        }
    }

    /// Убрать из кэша звуки, которых больше нет в списке.
    pub fn retain_paths(&self, paths: &[String]) {
        self.cache
            .lock()
            .unwrap()
            .retain(|(p, _), _| paths.iter().any(|x| x == p));
    }

    /// Домешать играющие звуки в `out` (стерео interleaved на частоте вывода).
    pub fn mix_into(&self, out: &mut [f32]) {
        let master = f32::from_bits(self.master.load(Relaxed));
        let mut voices = self.voices.lock().unwrap();
        if voices.is_empty() {
            return;
        }
        for v in voices.iter_mut() {
            let len = v.data.len();
            let gain = v.vol * master * (1.0 / 32768.0);
            for o in out.iter_mut() {
                if v.pos >= len {
                    if v.looped && len > 0 {
                        v.pos = 0;
                    } else {
                        break;
                    }
                }
                *o += v.data[v.pos] as f32 * gain;
                v.pos += 1;
            }
        }
        voices.retain(|v| v.looped || v.pos < v.data.len());
    }

    fn start(
        &self,
        data: Pcm,
        id: u64,
        name: &str,
        path: &str,
        vol: f32,
        looped: bool,
        exclusive: bool,
        layer: bool,
    ) {
        if data.is_empty() {
            return;
        }
        let mut voices = self.voices.lock().unwrap();
        if exclusive {
            voices.retain(|v| v.layer);
        }
        if voices.len() >= MAX_VOICES {
            voices.remove(0);
        }
        voices.push(Voice {
            data,
            pos: 0,
            vol,
            looped,
            path: path.to_string(),
            layer,
        });
        if let Some(stats) = self.stats.as_ref() {
            stats.record_sound_started(
                id,
                name.to_string(),
                self.season_clock.current_moment().year,
            );
        }
    }

    /// Запустить звук. Зацикленный звук при повторном вызове останавливается.
    /// `exclusive` — остановить остальные звуки, `layer` — этот звук играет поверх и не прерывается другими.
    pub fn play(
        self: &Arc<Self>,
        path: &str,
        id: u64,
        name: String,
        vol: f32,
        looped: bool,
        exclusive: bool,
        layer: bool,
    ) {
        if looped && self.is_playing(path) {
            self.stop(path);
            return;
        }
        let rate = self.rate.load(Relaxed);
        if rate == 0 {
            *self.status.lock().unwrap() = "Микшер остановлен: звуку некуда играть".into();
            return;
        }
        let key: Key = (path.to_string(), rate);
        if let Some(d) = self.cache_get(&key) {
            self.start(d, id, &name, path, vol, looped, exclusive, layer);
            return;
        }
        let me = self.clone();
        let path = path.to_string();
        std::thread::spawn(move || {
            let _g = DECODE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            // пока ждали очередь, звук мог уже декодироваться предзагрузкой
            let data = match me.cache_get(&key) {
                Some(d) => d,
                None => match decode_file(&path, rate) {
                    Ok(d) => {
                        let d = Arc::new(d);
                        me.insert_cache(key.clone(), d.clone());
                        d
                    }
                    Err(e) => {
                        *me.status.lock().unwrap() = format!("{}: {e}", short_name(&path));
                        return;
                    }
                },
            };
            me.start(data, id, &name, &path, vol, looped, exclusive, layer);
            me.status.lock().unwrap().clear();
        });
    }

    /// Заранее декодировать файл в кэш (чтобы первое нажатие бинда не задерживалось).
    /// Не делает ничего, если файл уже в кэше или в очереди, и пропускает загрузку,
    /// когда кэш заполнен больше чем на три четверти.
    pub fn preload(self: &Arc<Self>, path: &str) {
        let rate = self.rate.load(Relaxed);
        if rate == 0 {
            return;
        }
        let key: Key = (path.to_string(), rate);
        if self.cache.lock().unwrap().contains_key(&key) {
            return;
        }
        if !self.pending.lock().unwrap().insert(key.clone()) {
            return;
        }
        let me = self.clone();
        let path = path.to_string();
        std::thread::spawn(move || {
            {
                let _g = DECODE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let full = me.cache_bytes() > CACHE_BUDGET_BYTES / 4 * 3;
                if !full && me.cache_get(&key).is_none() {
                    match decode_file(&path, rate) {
                        Ok(d) => me.insert_cache(key.clone(), Arc::new(d)),
                        Err(e) => {
                            *me.status.lock().unwrap() = format!("{}: {e}", short_name(&path));
                        }
                    }
                }
            }
            me.pending.lock().unwrap().remove(&key);
        });
    }
}

fn short_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string()
}

#[cfg(test)]
mod stats_tests {
    use super::*;
    use chrono::Datelike;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn stats_path() -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("voice-mixer-pad-{}-{stamp}", std::process::id()))
            .join("stats.json")
    }

    #[test]
    fn successful_start_records_once() {
        let path = stats_path();
        let stats = Arc::new(StatsRecorder::open_at(path.clone()).unwrap());
        let pad = Pad::new_with_stats(Some(Arc::clone(&stats)));
        pad.start(
            Arc::new(vec![0, 1]),
            7,
            "Клип",
            "clip.wav",
            1.0,
            false,
            false,
            false,
        );
        stats.flush().unwrap();
        let year = stats.snapshot(chrono::Local::now().year());
        assert_eq!(year.sound_playbacks, 1);
        drop(pad);
        drop(stats);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn failed_decode_records_nothing() {
        let path = stats_path();
        let stats = Arc::new(StatsRecorder::open_at(path.clone()).unwrap());
        let pad = Pad::new_with_stats(Some(Arc::clone(&stats)));
        pad.rate.store(48_000, Relaxed);
        pad.play(
            "missing-voice-mixer-test-file.wav",
            7,
            "Не должен считаться".into(),
            1.0,
            false,
            false,
            false,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while pad.status.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!pad.status.lock().unwrap().is_empty());
        stats.flush().unwrap();
        assert_eq!(
            stats.snapshot(chrono::Local::now().year()).sound_playbacks,
            0
        );
        drop(pad);
        drop(stats);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn loop_toggle_stop_does_not_record_another_playback() {
        let path = stats_path();
        let stats = Arc::new(StatsRecorder::open_at(path.clone()).unwrap());
        let pad = Pad::new_with_stats(Some(Arc::clone(&stats)));
        pad.start(
            Arc::new(vec![0, 1]),
            7,
            "Клип",
            "clip.wav",
            1.0,
            true,
            false,
            false,
        );
        pad.play("clip.wav", 7, "Клип".into(), 1.0, true, false, false);
        stats.flush().unwrap();
        assert_eq!(
            stats.snapshot(chrono::Local::now().year()).sound_playbacks,
            1
        );
        drop(pad);
        drop(stats);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

/// Декодировать файл в стерео interleaved i16 на частоте `out_rate`.
fn decode_file(path: &str, out_rate: u32) -> Result<Vec<i16>, String> {
    let file = File::open(path).map_err(|e| format!("не удалось открыть файл ({e})"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
    {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("формат не поддерживается ({e})"))?;
    let mut format = probed.format;
    let (track_id, in_rate, params) = {
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or("в файле нет звуковой дорожки")?;
        let rate = track
            .codec_params
            .sample_rate
            .ok_or("неизвестная частота дискретизации")?;
        (track.id, rate, track.codec_params.clone())
    };
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| format!("кодек не поддерживается ({e})"))?;

    let max = in_rate as usize * MAX_SECONDS * 2;
    let mut stereo: Vec<f32> = Vec::new();
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("{e}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let ch = spec.channels.count().max(1);
                let need = decoded.capacity() * ch;
                if sbuf.as_ref().map(|b| b.capacity() < need).unwrap_or(true) {
                    sbuf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
                }
                if let Some(b) = sbuf.as_mut() {
                    b.copy_interleaved_ref(decoded);
                    for fr in b.samples().chunks_exact(ch) {
                        let l = fr[0];
                        let r = if ch > 1 { fr[1] } else { fr[0] };
                        stereo.push(l);
                        stereo.push(r);
                    }
                }
                if stereo.len() >= max {
                    break;
                }
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }
    if stereo.is_empty() {
        return Err("файл пустой или не удалось декодировать".into());
    }
    let mut out: Vec<f32> = if in_rate == out_rate {
        stereo
    } else if let Some(o) = resample_sinc(&stereo, in_rate, out_rate) {
        o
    } else {
        // «неудобное» соотношение частот: кубическая интерполяция
        let mut rs = Resampler::new(in_rate, out_rate);
        let mut o = Vec::with_capacity(stereo.len() * out_rate as usize / in_rate as usize + 8);
        rs.process(&stereo, &mut o);
        o
    };
    if out.len() % 2 != 0 {
        out.pop();
    }
    let pcm: Vec<i16> = out
        .iter()
        .map(|&x| (x.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect();
    Ok(pcm)
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Качественный ресемплинг стерео interleaved (оконный sinc, окно Блэкмана, 32 отсчёта, фильтр от алиасинга).
/// Возвращает None, если частоты дают слишком большую таблицу коэффициентов.
fn resample_sinc(input: &[f32], in_rate: u32, out_rate: u32) -> Option<Vec<f32>> {
    const H: usize = 16;
    const TAPS: usize = 2 * H;
    let g = gcd(in_rate as u64, out_rate as u64);
    let l = (out_rate as u64 / g) as usize; // число фаз
    let m = (in_rate as u64 / g) as usize; // шаг по входу на l выходных отсчётов
    if l == 0 || m == 0 || l > 2048 {
        return None;
    }
    let cutoff = (out_rate as f64 / in_rate as f64).min(1.0);
    let pi = std::f64::consts::PI;
    let mut table = vec![0f32; l * TAPS];
    for ph in 0..l {
        let frac = ph as f64 / l as f64;
        let mut tmp = [0f64; TAPS];
        let mut sum = 0.0;
        for k in 0..TAPS {
            let d = (k as f64 - (H as f64 - 1.0)) - frac;
            let x = d * cutoff;
            let sinc = if x.abs() < 1e-12 {
                1.0
            } else {
                (pi * x).sin() / (pi * x)
            };
            let wx = d / H as f64;
            let win = if wx.abs() >= 1.0 {
                0.0
            } else {
                0.42 + 0.5 * (pi * wx).cos() + 0.08 * (2.0 * pi * wx).cos()
            };
            tmp[k] = cutoff * sinc * win;
            sum += tmp[k];
        }
        for k in 0..TAPS {
            table[ph * TAPS + k] = (tmp[k] / sum) as f32;
        }
    }
    let frames_in = input.len() / 2;
    let frames_out = (frames_in as u64 * l as u64 / m as u64) as usize;
    let mut out = Vec::with_capacity(frames_out * 2);
    for n in 0..frames_out {
        let pos = n as u64 * m as u64;
        let i = (pos / l as u64) as isize;
        let ph = (pos % l as u64) as usize;
        let row = &table[ph * TAPS..(ph + 1) * TAPS];
        let (mut sl, mut sr) = (0f32, 0f32);
        for k in 0..TAPS {
            let j = i + k as isize - (H as isize - 1);
            if j >= 0 && (j as usize) < frames_in {
                let ju = j as usize;
                let w = row[k];
                sl += input[2 * ju] * w;
                sr += input[2 * ju + 1] * w;
            }
        }
        out.push(sl);
        out.push(sr);
    }
    Some(out)
}
