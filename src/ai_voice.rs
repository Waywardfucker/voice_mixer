//! Local RVC voice conversion backend for Linux and Windows.
//!
//! Inference runs in a dedicated thread, away from the CPAL callback. Audio is
//! converted in one-second windows, so this mode adds noticeable latency.
//! Incoming audio is kept in a bounded queue: when inference is slower than
//! real time, the converted voice is delivered late (oldest blocks are
//! dropped once the queue is full) instead of mixing dry microphone audio into
//! the result.

use crate::ai_models::{self, AiVoiceConfig, ENGINE_MAOLAN_RVC};
use crate::config::VoiceCfg;
use crate::engine::{Resampler, Source};
use crate::voice::VoiceFx;
use maolan_vocal::{BackendChoice, RvcConfig, RvcPipeline};
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const BATCH_FRAMES: usize = 48_000;
/// Maximum queued audio: 30 seconds of stereo at 48 kHz (~11.5 MB).
/// Latency is acceptable for this mode, so slow inference gets time to finish.
const MAX_PENDING_SAMPLES: usize = 48_000 * 2 * 30;
/// How many old samples to drop at once when the queue overflows.
const DROP_SAMPLES: usize = 48_000 * 2;
const CROSSFADE_SAMPLES: usize = 960;
const LOAD_RETRY_INTERVAL: Duration = Duration::from_secs(10);
const MAX_LOG_BYTES: u64 = 1024 * 1024;

fn ai_log_path() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));

    #[cfg(not(any(windows, target_os = "linux")))]
    let base = PathBuf::from(".");

    base.join("VoiceMixer").join("ai-voice.log")
}

/// Пишет диагностику ИИ-голоса рядом с конфигом: выбор ускорителя,
/// ошибки загрузки и время обработки каждого блока.
fn ai_log(message: impl AsRef<str>) {
    let path = ai_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES) {
        let _ = std::fs::write(&path, b"");
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(file, "[{timestamp}] {}", message.as_ref());
    }
}

fn short_reason(reason: &str) -> String {
    let single_line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = single_line.chars().take(180).collect();
    if single_line.chars().count() > 180 {
        short.push('…');
    }
    short
}

struct QueueState {
    stereo: VecDeque<f32>,
    config: Option<AiVoiceConfig>,
    revision: u64,
    closed: bool,
    dropped_batches: u64,
}

struct AiQueue {
    max_pending_samples: usize,
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl AiQueue {
    fn new(max_pending_samples: usize) -> Self {
        Self {
            max_pending_samples,
            state: Mutex::new(QueueState {
                stereo: VecDeque::new(),
                config: None,
                revision: 0,
                closed: false,
                dropped_batches: 0,
            }),
            ready: Condvar::new(),
        }
    }

    /// Called from the microphone audio callback. Never blocks on inference and
    /// keeps memory bounded by discarding the oldest blocks on overflow.
    fn push(&self, revision: u64, config: AiVoiceConfig, stereo: &[f32]) {
        if stereo.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if state.revision != revision || state.config.as_ref() != Some(&config) {
            state.stereo.clear();
            state.revision = revision;
            state.config = Some(config);
            state.dropped_batches = 0;
        }
        state.stereo.extend(stereo.iter().copied());
        if state.stereo.len() > self.max_pending_samples {
            let excess = state.stereo.len() - self.max_pending_samples;
            let drop = (excess.max(DROP_SAMPLES) + 1) & !1;
            let drop = drop.min(state.stereo.len());
            state.stereo.drain(..drop);
            state.dropped_batches = state.dropped_batches.saturating_add(1);
        }
        self.ready.notify_one();
    }

    fn disable(&self, revision: u64) {
        let mut state = self.state.lock().unwrap();
        state.stereo.clear();
        state.config = None;
        state.revision = revision;
        state.dropped_batches = 0;
        self.ready.notify_all();
    }

    /// Registers the active config without queueing audio. Used while the
    /// model is loading, when the microphone still passes through dry.
    fn ensure_config(&self, revision: u64, config: AiVoiceConfig) {
        let mut state = self.state.lock().unwrap();
        if state.revision != revision || state.config.as_ref() != Some(&config) {
            state.stereo.clear();
            state.revision = revision;
            state.config = Some(config);
            state.dropped_batches = 0;
            self.ready.notify_all();
        }
    }

    fn clear_audio(&self) {
        let mut state = self.state.lock().unwrap();
        state.stereo.clear();
        state.dropped_batches = 0;
    }

    fn pending_frames(&self) -> usize {
        self.state.lock().unwrap().stereo.len() / 2
    }

    /// После догоняющей обработки оставляет в очереди только самый свежий
    /// блок, чтобы задержка не копилась и буфер воспроизведения не переполнялся.
    fn trim_to_latest(&self, max_frames: usize) {
        let mut state = self.state.lock().unwrap();
        let max_samples = max_frames * 2;
        let len = state.stereo.len();
        if len > max_samples {
            let mut drop = len - max_samples;
            drop += drop & 1;
            state.stereo.drain(..drop.min(len));
            state.dropped_batches = state.dropped_batches.saturating_add(1);
        }
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.stereo.clear();
        state.closed = true;
        self.ready.notify_all();
    }

    fn take(&self, seen_revision: &mut u64, retry_after: Option<Duration>) -> Option<QueueEvent> {
        let deadline = retry_after.map(|duration| Instant::now() + duration);
        let mut state = self.state.lock().unwrap();
        loop {
            if state.closed {
                return None;
            }
            if state.config.is_none() {
                if state.revision != *seen_revision {
                    *seen_revision = state.revision;
                    return Some(QueueEvent::Disabled);
                }
            } else {
                let revision_changed = state.revision != *seen_revision;
                if state.stereo.len() >= BATCH_FRAMES * 2 {
                    let mut stereo = Vec::with_capacity(BATCH_FRAMES * 2);
                    stereo.extend(state.stereo.drain(..BATCH_FRAMES * 2));
                    *seen_revision = state.revision;
                    let dropped = std::mem::take(&mut state.dropped_batches);
                    return Some(QueueEvent::Batch(QueueBatch {
                        revision: state.revision,
                        config: state.config.clone().expect("config checked above"),
                        stereo,
                        dropped,
                    }));
                }
                if revision_changed {
                    *seen_revision = state.revision;
                    return Some(QueueEvent::Configure {
                        revision: state.revision,
                        config: state.config.clone().expect("config checked above"),
                    });
                }
            }
            if let Some(deadline) = deadline {
                let now = Instant::now();
                if now >= deadline {
                    return Some(QueueEvent::Retry);
                }
                let (next_state, _) = self.ready.wait_timeout(state, deadline - now).unwrap();
                state = next_state;
            } else {
                state = self.ready.wait(state).unwrap();
            }
        }
    }
}

pub(crate) struct AiSender {
    queue: Arc<AiQueue>,
}

impl AiSender {
    pub(crate) fn push(&self, revision: u64, config: AiVoiceConfig, stereo: &[f32]) {
        self.queue.push(revision, config, stereo);
    }

    pub(crate) fn disable(&self, revision: u64) {
        self.queue.disable(revision);
    }

    pub(crate) fn ensure_config(&self, revision: u64, config: AiVoiceConfig) {
        self.queue.ensure_config(revision, config);
    }
}

impl Drop for AiSender {
    fn drop(&mut self) {
        self.queue.close();
    }
}

struct QueueBatch {
    revision: u64,
    config: AiVoiceConfig,
    stereo: Vec<f32>,
    dropped: u64,
}

enum QueueEvent {
    Disabled,
    Batch(QueueBatch),
    Configure {
        revision: u64,
        config: AiVoiceConfig,
    },
    Retry,
}

pub(crate) fn spawn_worker(source: Arc<Source>, output_rate: u32) -> AiSender {
    let queue = Arc::new(AiQueue::new(MAX_PENDING_SAMPLES));
    let worker_queue = queue.clone();
    thread::Builder::new()
        .name("voice-mixer-rvc".into())
        .spawn(move || worker_loop(worker_queue, source, output_rate))
        .expect("failed to start AI voice worker");
    AiSender { queue }
}

struct LoadState {
    pipeline: Option<RvcPipeline>,
    backend: &'static str,
    fallback_reason: Option<String>,
    target: Option<(PathBuf, usize)>,
    last_attempt: Option<Instant>,
}

impl LoadState {
    fn status(&self, suffix: &str) -> String {
        match &self.fallback_reason {
            Some(reason) => format!(
                "ИИ-голос работает на {} · Vulkan недоступен ({reason}) · {suffix}",
                self.backend
            ),
            None => format!("ИИ-голос работает на {} · {suffix}", self.backend),
        }
    }

    fn is_loaded_for(&self, config: &AiVoiceConfig) -> bool {
        self.pipeline.is_some()
            && self.target.as_ref() == Some(&(config.model_dir.clone(), config.speaker_id))
    }

    /// Loads the model if needed. Returns true when the pipeline is ready for
    /// the requested config.
    fn ensure(&mut self, source: &Source, config: &AiVoiceConfig, revision: u64) -> bool {
        if self.is_loaded_for(config) {
            return true;
        }
        let target = (config.model_dir.clone(), config.speaker_id);
        let recently_failed = self.pipeline.is_none()
            && self.target.as_ref() == Some(&target)
            && self
                .last_attempt
                .is_some_and(|at| at.elapsed() < LOAD_RETRY_INTERVAL);
        if recently_failed {
            return false;
        }
        self.target = Some(target);
        self.last_attempt = Some(Instant::now());
        self.pipeline = None;
        source.set_ai_ready(false);
        source.set_ai_status("Загружаем RVC-модель…");
        match load_pipeline(config) {
            Ok(LoadedPipeline {
                pipeline: next,
                backend,
                fallback_reason,
            }) => {
                if source.ai_voice_revision() != revision {
                    // Settings changed while the model was loading. Try again
                    // immediately for the new settings instead of waiting for
                    // the retry interval.
                    self.target = None;
                    self.last_attempt = None;
                    return false;
                }
                self.pipeline = Some(next);
                self.backend = backend;
                self.fallback_reason = fallback_reason;
                source.set_ai_status(self.status("задержка увеличена"));
                true
            }
            Err(error) => {
                self.fallback_reason = None;
                source.set_ai_status(format!("ИИ-модель не загружена: {error}"));
                false
            }
        }
    }
}

fn worker_loop(queue: Arc<AiQueue>, source: Arc<Source>, output_rate: u32) {
    let mut seen_revision = 0u64;
    let mut active_revision = 0u64;
    let mut load = LoadState {
        pipeline: None,
        backend: "CPU",
        fallback_reason: None,
        target: None,
        last_attempt: None,
    };
    let mut output_resampler = Resampler::new(48_000, output_rate);
    let mut converted_stereo = Vec::with_capacity(BATCH_FRAMES * 2);
    let mut output = Vec::with_capacity(BATCH_FRAMES * 2);
    let mut previous_tail: Option<Vec<f32>> = None;
    let mut pitch_fx = VoiceFx::new();
    let mut pitch_setting = i32::MIN;

    loop {
        // When the last load attempt failed, wake up periodically to retry it
        // while the dry microphone path keeps working.
        let retry_after = if load.pipeline.is_none() && load.target.is_some() {
            Some(LOAD_RETRY_INTERVAL)
        } else {
            None
        };
        let event = match queue.take(&mut seen_revision, retry_after) {
            Some(event) => event,
            None => break,
        };

        match event {
            QueueEvent::Disabled => {
                source.set_ai_ready(false);
                load.pipeline = None;
                load.fallback_reason = None;
                load.target = None;
                load.last_attempt = None;
                active_revision = seen_revision;
                previous_tail = None;
                output_resampler = Resampler::new(48_000, output_rate);
                source.set_ai_status("ИИ-голос выключен");
            }
            QueueEvent::Configure { revision, config } => {
                if revision != active_revision {
                    active_revision = revision;
                    previous_tail = None;
                }
                if load.ensure(&source, &config, revision) {
                    // The microphone passes dry audio while loading, so drop
                    // any audio queued before the model became ready.
                    queue.clear_audio();
                    source.set_ai_ready(true);
                }
            }
            QueueEvent::Retry => {
                let Some(config) = source.ai_voice_config() else {
                    continue;
                };
                let revision = source.ai_voice_revision();
                if load.ensure(&source, &config, revision) {
                    queue.clear_audio();
                    source.set_ai_ready(true);
                }
            }
            QueueEvent::Batch(batch) => {
                let QueueBatch {
                    revision,
                    config,
                    stereo,
                    dropped,
                } = batch;
                if revision != active_revision {
                    active_revision = revision;
                    previous_tail = None;
                }
                let was_loaded = load.is_loaded_for(&config);
                if !load.ensure(&source, &config, revision) {
                    // Model failed to load: keep the microphone usable with
                    // dry audio and retry loading after a pause.
                    push_stereo(
                        &stereo,
                        &source,
                        &mut output_resampler,
                        &mut output,
                        &config,
                        revision,
                    );
                    continue;
                }
                if !was_loaded {
                    // The model was reloaded (for example after speaker change).
                    queue.clear_audio();
                    previous_tail = None;
                    output_resampler = Resampler::new(48_000, output_rate);
                }
                source.set_ai_ready(true);
                if source.ai_voice_revision() != revision {
                    continue;
                }

                let mut mono = Vec::with_capacity(BATCH_FRAMES);
                mono.extend(
                    stereo
                        .chunks_exact(2)
                        .map(|frame| (frame[0] + frame[1]) * 0.5),
                );
                let input_rms = rms_level(&mono);
                let convert_started = Instant::now();
                let infer_started = Instant::now();
                let result = load
                    .pipeline
                    .as_ref()
                    .expect("pipeline checked above")
                    .infer(&mono, 48_000);
                ai_log(format!(
                    "batch backend={} samples={} infer={:.2}s dropped={} in_rms={:.4}",
                    load.backend,
                    mono.len(),
                    infer_started.elapsed().as_secs_f64(),
                    dropped,
                    input_rms
                ));
                if source.ai_voice_revision() != revision {
                    // The user changed the model or preset while inference was running.
                    continue;
                }
                match result {
                    Ok(mut converted) => {
                        if dropped > 0 {
                            previous_tail = None;
                            source.set_ai_status(load.status("очередь отстаёт, старые блоки пропущены"));
                        } else {
                            source.set_ai_status(load.status("задержка увеличена"));
                        }
                        apply_rms_match(&mono, &mut converted, config.rms_mix_rate);
                        ai_log(format!(
                            "converted rms={:.4} peak={:.4}",
                            rms_level(&converted),
                            converted.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
                        ));
                        if pitch_setting != config.pitch_shift {
                            let mut fx_config = VoiceCfg::default();
                            fx_config.pitch_st = config.pitch_shift as f32;
                            pitch_fx.update(&fx_config);
                            pitch_setting = config.pitch_shift;
                        }
                        converted_stereo.clear();
                        converted_stereo.reserve(converted.len() * 2);
                        for sample in &converted {
                            converted_stereo.extend_from_slice(&[*sample, *sample]);
                        }
                        pitch_fx.process(&mut converted_stereo);
                        if let Some(tail) = previous_tail.take() {
                            let fade = CROSSFADE_SAMPLES.min(converted.len()).min(tail.len());
                            for index in 0..fade {
                                let blend = (index + 1) as f32 / fade as f32;
                                let current = converted_stereo[index * 2];
                                let blended = tail[index] * (1.0 - blend) + current * blend;
                                converted_stereo[index * 2] = blended;
                                converted_stereo[index * 2 + 1] = blended;
                            }
                        }
                        if converted.len() >= CROSSFADE_SAMPLES {
                            previous_tail =
                                Some(converted[converted.len() - CROSSFADE_SAMPLES..].to_vec());
                        }
                        push_stereo(
                            &converted_stereo,
                            &source,
                            &mut output_resampler,
                            &mut output,
                            &config,
                            revision,
                        );
                    }
                    Err(error) => {
                        ai_log(format!("inference failed: {error:#}"));
                        source.set_ai_status(format!("Ошибка обработки ИИ-голоса: {error}"));
                        push_stereo(
                            &stereo,
                            &source,
                            &mut output_resampler,
                            &mut output,
                            &config,
                            revision,
                        );
                    }
                }

                // Converted audio is pushed in one-second blocks. When the
                // model is faster than real time, wait for the next block to
                // arrive instead of racing ahead and overflowing playback.
                queue.trim_to_latest(BATCH_FRAMES);
                if source.ai_voice_revision() == revision && queue.pending_frames() < BATCH_FRAMES {
                    let pace = Duration::from_secs_f64(BATCH_FRAMES as f64 / 48_000.0);
                    if let Some(rest) = pace.checked_sub(convert_started.elapsed()) {
                        thread::sleep(rest);
                    }
                }
            }
        }
    }
}

struct LoadedPipeline {
    pipeline: RvcPipeline,
    backend: &'static str,
    fallback_reason: Option<String>,
}

fn load_pipeline(config: &AiVoiceConfig) -> Result<LoadedPipeline, String> {
    load_pipeline_with_backend(config, true)
}

fn load_pipeline_with_backend(
    config: &AiVoiceConfig,
    prefer_vulkan: bool,
) -> Result<LoadedPipeline, String> {
    let root = config
        .model_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| config.model_dir.clone());
    let shared = ai_models::shared_rvc_dir(&root);
    let manifest =
        ai_models::validate_model_dir_with_companions(&config.model_dir, Some(&shared))?;
    if manifest.engine != ENGINE_MAOLAN_RVC {
        return Err("пакет использует неподдерживаемый движок RVC".into());
    }
    let companion = |name: &str| {
        let local = config.model_dir.join(name);
        if local.is_file() {
            local
        } else {
            shared.join(name)
        }
    };
    let base = RvcConfig {
        backend: BackendChoice::Vulkan,
        burnpack_path: Some(config.model_dir.join("generator.bpk")),
        hubert_path: Some(companion(ai_models::SHARED_HUBERT_FILE)),
        rmvpe_path: Some(companion(ai_models::SHARED_RMVPE_FILE)),
        speaker_id: config.speaker_id,
        target_sr: 48_000,
        pitch_shift_semitones: 0,
        rms_mix_rate: 0.0,
        ..RvcConfig::default()
    };

    if !prefer_vulkan {
        let started = Instant::now();
        return match RvcPipeline::new(RvcConfig {
            backend: BackendChoice::Cpu,
            ..base
        }) {
            Ok(pipeline) => {
                ai_log(format!(
                    "CPU pipeline ready in {:.2}s",
                    started.elapsed().as_secs_f64()
                ));
                Ok(LoadedPipeline {
                    pipeline,
                    backend: "CPU",
                    fallback_reason: None,
                })
            }
            Err(error) => {
                ai_log(format!("CPU pipeline failed: {error:#}"));
                Err(format!("CPU: {error}"))
            }
        };
    }

    let started = Instant::now();
    match RvcPipeline::new(base.clone()) {
        Ok(pipeline) => {
            ai_log(format!(
                "Vulkan pipeline ready in {:.2}s ({}): {}",
                started.elapsed().as_secs_f64(),
                config.model_dir.display(),
                config.speaker_id
            ));
            Ok(LoadedPipeline {
                pipeline,
                backend: "Vulkan",
                fallback_reason: None,
            })
        }
        Err(gpu_error) => {
            let gpu_text = format!("{gpu_error:#}");
            ai_log(format!(
                "Vulkan pipeline failed after {:.2}s: {gpu_text}",
                started.elapsed().as_secs_f64()
            ));
            let cpu = RvcConfig {
                backend: BackendChoice::Cpu,
                ..base
            };
            let cpu_started = Instant::now();
            match RvcPipeline::new(cpu) {
                Ok(pipeline) => {
                    ai_log(format!(
                        "CPU fallback ready in {:.2}s",
                        cpu_started.elapsed().as_secs_f64()
                    ));
                    Ok(LoadedPipeline {
                        pipeline,
                        backend: "CPU",
                        fallback_reason: Some(short_reason(&gpu_text)),
                    })
                }
                Err(cpu_error) => {
                    ai_log(format!("CPU fallback failed: {cpu_error:#}"));
                    Err(format!("Vulkan: {gpu_error}; CPU: {cpu_error}"))
                }
            }
        }
    }
}

fn apply_rms_match(input: &[f32], output: &mut [f32], amount: f32) {
    let amount = amount.clamp(0.0, 1.0);
    if amount == 0.0 || input.is_empty() || output.is_empty() {
        return;
    }
    let input_rms = rms_level(input);
    let output_rms = rms_level(output);
    if output_rms > 1.0e-7 {
        let gain = (input_rms / output_rms).powf(amount).clamp(0.1, 10.0);
        output.iter_mut().for_each(|sample| *sample *= gain);
    }
}

fn rms_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
}

fn push_stereo(
    stereo_48k: &[f32],
    source: &Source,
    resampler: &mut Resampler,
    output: &mut Vec<f32>,
    config: &AiVoiceConfig,
    revision: u64,
) {
    if source.ai_voice_revision() != revision || source.ai_voice_config().as_ref() != Some(config) {
        return;
    }
    output.clear();
    resampler.process(stereo_48k, output);
    source.push(output);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn test_config() -> AiVoiceConfig {
        AiVoiceConfig {
            model_dir: PathBuf::from("test-model"),
            pitch_shift: 0,
            speaker_id: 0,
            rms_mix_rate: 0.0,
        }
    }

    #[test]
    fn queue_returns_one_second_batches_in_order() {
        let queue = AiQueue::new(MAX_PENDING_SAMPLES);
        let config = test_config();
        let first = vec![0.25f32; BATCH_FRAMES * 2];
        let second = vec![0.5f32; BATCH_FRAMES * 2];
        queue.push(1, config.clone(), &first);
        queue.push(1, config, &second);
        let mut seen = 0;
        match queue.take(&mut seen, None).expect("first batch") {
            QueueEvent::Batch(batch) => {
                assert_eq!(batch.revision, 1);
                assert_eq!(batch.stereo.len(), BATCH_FRAMES * 2);
                assert_eq!(batch.stereo[0], 0.25);
                assert_eq!(batch.dropped, 0);
            }
            _ => panic!("expected a batch"),
        }
        match queue.take(&mut seen, None).expect("second batch") {
            QueueEvent::Batch(batch) => assert_eq!(batch.stereo[0], 0.5),
            _ => panic!("expected a batch"),
        }
    }

    #[test]
    fn queue_drops_oldest_audio_when_overflowing() {
        let queue = AiQueue::new(BATCH_FRAMES * 2 * 3);
        let config = test_config();
        for index in 1..=4u32 {
            let level = index as f32 / 10.0;
            queue.push(1, config.clone(), &vec![level; BATCH_FRAMES * 2]);
        }
        let mut seen = 0;
        match queue.take(&mut seen, None).expect("batch") {
            QueueEvent::Batch(batch) => {
                // The first second was discarded, so the oldest remaining block
                // is the second one.
                assert_eq!(batch.stereo[0], 0.2);
                assert_eq!(batch.dropped, 1);
            }
            _ => panic!("expected a batch"),
        }
    }

    #[test]
    fn queue_resets_audio_when_config_changes() {
        let queue = AiQueue::new(MAX_PENDING_SAMPLES);
        let mut config = test_config();
        queue.push(1, config.clone(), &vec![0.3f32; BATCH_FRAMES * 2]);
        config.pitch_shift = 4;
        queue.push(2, config, &vec![0.7f32; BATCH_FRAMES * 2]);
        let mut seen = 0;
        match queue.take(&mut seen, None).expect("batch") {
            QueueEvent::Batch(batch) => {
                assert_eq!(batch.revision, 2);
                assert_eq!(batch.config.pitch_shift, 4);
                assert_eq!(batch.stereo[0], 0.7);
            }
            _ => panic!("expected a batch"),
        }
    }

    #[test]
    fn queue_reports_disabled_revision() {
        let queue = AiQueue::new(MAX_PENDING_SAMPLES);
        let mut seen = 0;
        queue.disable(3);
        assert!(matches!(
            queue.take(&mut seen, None),
            Some(QueueEvent::Disabled)
        ));
        assert_eq!(seen, 3);
    }

    #[test]
    fn queue_reports_config_changes_without_audio() {
        let queue = AiQueue::new(MAX_PENDING_SAMPLES);
        let config = test_config();
        let mut seen = 0;
        queue.ensure_config(1, config.clone());
        match queue.take(&mut seen, None).expect("configure event") {
            QueueEvent::Configure {
                revision,
                config: received,
            } => {
                assert_eq!(revision, 1);
                assert_eq!(received, config);
            }
            _ => panic!("expected configure event"),
        }
    }

    #[test]
    fn queue_retry_wakes_after_timeout() {
        let queue = AiQueue::new(MAX_PENDING_SAMPLES);
        let config = test_config();
        let mut seen = 0;
        queue.ensure_config(1, config);
        match queue.take(&mut seen, None).expect("configure event") {
            QueueEvent::Configure { .. } => {}
            _ => panic!("expected configure event"),
        }
        let started = Instant::now();
        assert!(matches!(
            queue.take(&mut seen, Some(Duration::from_millis(10))),
            Some(QueueEvent::Retry)
        ));
        assert!(started.elapsed() >= Duration::from_millis(5));
    }

    #[test]
    fn rms_matching_is_bounded_and_preserves_silence() {
        let input = [0.5; 4];
        let mut output = [0.1; 4];
        apply_rms_match(&input, &mut output, 1.0);
        assert!(output.iter().all(|sample| (*sample - 0.5).abs() < 1e-6));

        let mut silence = [0.0; 4];
        apply_rms_match(&input, &mut silence, 1.0);
        assert_eq!(silence, [0.0; 4]);
    }

    #[test]
    fn missing_bundle_returns_a_clear_error() {
        let config = AiVoiceConfig {
            model_dir: std::env::temp_dir().join("voice-mixer-missing-rvc-bundle"),
            pitch_shift: 0,
            speaker_id: 0,
            rms_mix_rate: 0.0,
        };
        assert!(load_pipeline(&config).is_err());
    }

    #[test]
    #[ignore = "requires VOICE_MIXER_RVC_TEST_DIR with licensed BurnPack RVC assets"]
    fn converts_audio_with_local_rvc_bundle() {
        let Some(folder) = std::env::var_os("VOICE_MIXER_RVC_TEST_DIR") else {
            return;
        };
        let config = AiVoiceConfig {
            model_dir: folder.into(),
            pitch_shift: 0,
            speaker_id: 0,
            rms_mix_rate: 0.0,
        };
        let started = Instant::now();
        let prefer_vulkan = std::env::var("VOICE_MIXER_RVC_FORCE_CPU").ok().as_deref() != Some("1");
        let loaded =
            load_pipeline_with_backend(&config, prefer_vulkan).expect("load local RVC pipeline");
        let (pipeline, backend) = (loaded.pipeline, loaded.backend);
        let load_elapsed = started.elapsed();
        let input = (0..48_000)
            .map(|index| {
                let t = index as f32 / 48_000.0;
                0.15 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
            })
            .collect::<Vec<_>>();
        let started = Instant::now();
        let output = pipeline.infer(&input, 48_000).expect("convert audio");
        let infer_elapsed = started.elapsed();
        eprintln!(
            "RVC backend={backend} load={load_elapsed:?} infer_1s={infer_elapsed:?} output_samples={}",
            output.len()
        );
        assert!((output.len() as isize - input.len() as isize).abs() <= 480);
        assert!(output.iter().all(|sample| sample.is_finite()));
        assert!(output.iter().any(|sample| sample.abs() > 1.0e-4));
    }

    #[test]
    #[ignore = "requires VOICE_MIXER_RVC_TEST_DIR to profile inference stages"]
    fn profiles_rvc_inference_stages() {
        use burn::tensor::{
            wgpu::{MemoryConfiguration, WgpuBackend},
            Device, Int, Tensor, TensorData,
        };
        let Some(folder) = std::env::var_os("VOICE_MIXER_RVC_TEST_DIR") else {
            return;
        };
        let folder = PathBuf::from(folder);
        let shared = folder
            .parent()
            .expect("model folder parent")
            .join(".rvc-shared");
        let device = Device::wgpu_options()
            .graphics_api(WgpuBackend::Vulkan)
            .memory_config(MemoryConfiguration::ExclusivePages)
            .init()
            .expect("create Vulkan device");
        let hubert = maolan_vocal::hubert::HubertEncoder::load(
            shared.join(ai_models::SHARED_HUBERT_FILE),
            device.clone(),
        )
        .expect("load hubert");
        let rmvpe = maolan_vocal::rmvpe::Rmvpe::load(
            &shared.join(ai_models::SHARED_RMVPE_FILE),
            device.clone(),
        )
        .expect("load rmvpe");
        let generator = maolan_vocal::native::Generator::load(
            &folder.join("generator.bpk"),
            device.clone(),
        )
        .expect("load generator");
        let x16: Vec<f32> = (0..16_000)
            .map(|index| 0.15 * (index as f32 * 0.031).sin())
            .collect();
        let (chunk, context) = (16000usize, 1920usize);
        let rate = generator.sample_rate();
        let hop = rate as usize / 100;
        eprintln!(
            "profile input16k={} generator_rate={} uses_pitch={}",
            x16.len(),
            rate,
            generator.uses_pitch()
        );
        for pass in 0..2 {
            let start = 0;
            let end = (start + chunk).min(x16.len());
            let n = (end - start).div_ceil(160);
            let frames = n + 2 * context / 160;
            let padded: Vec<f32> = (0..frames * 160 + 400)
                .map(|i| {
                    let last = x16.len() - 1;
                    let pos = (start + i).abs_diff(context) % (2 * last).max(1);
                    x16[pos.min(2 * last - pos)]
                })
                .collect();
            let started = Instant::now();
            let units = hubert.encode(&padded).expect("hubert encode");
            let hubert_elapsed = started.elapsed();
            let indices = Tensor::<1, Int>::from_data(
                TensorData::new((0..frames).map(|i| (i / 2) as i32).collect::<Vec<_>>(), [frames]),
                &device,
            );
            let started = Instant::now();
            let units = units.select(0, indices);
            let mut pitch = rmvpe.estimate(&padded).expect("rmvpe estimate");
            pitch.truncate(frames);
            let pitch_elapsed = started.elapsed();
            let started = Instant::now();
            let rendered = generator.render(units, &pitch, 0).expect("generator render");
            let render_elapsed = started.elapsed();
            let _ = hop;
            eprintln!(
                "pass {pass}: n={n} frames={frames} padded={} hubert={hubert_elapsed:?} rmvpe={pitch_elapsed:?} render={render_elapsed:?} out={}",
                padded.len(),
                rendered.len()
            );
        }
    }

    #[test]
    #[ignore = "requires VOICE_MIXER_RVC_TEST_DIR to check parallel inference"]
    fn parallel_rvc_inference_scales() {
        let Some(folder) = std::env::var_os("VOICE_MIXER_RVC_TEST_DIR") else {
            return;
        };
        let config = AiVoiceConfig {
            model_dir: folder.into(),
            pitch_shift: 0,
            speaker_id: 0,
            rms_mix_rate: 0.0,
        };
        let loaded = load_pipeline_with_backend(&config, true).expect("load local RVC pipeline");
        let pipeline = std::sync::Arc::new(loaded.pipeline);
        let input: Vec<f32> = (0..48_000)
            .map(|index| 0.15 * (index as f32 * 0.031).sin())
            .collect();
        let started = Instant::now();
        let _ = pipeline.infer(&input, 48_000).expect("warm-up infer");
        eprintln!("warm-up {:?}", started.elapsed());
        let started = Instant::now();
        let _ = pipeline.infer(&input, 48_000).expect("sequential infer");
        eprintln!("sequential 1x {:?}", started.elapsed());
        let started = Instant::now();
        let handles: Vec<_> = (0..3)
            .map(|_| {
                let pipeline = pipeline.clone();
                let input = input.clone();
                std::thread::spawn(move || pipeline.infer(&input, 48_000).expect("parallel infer"))
            })
            .collect();
        let outputs: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join infer thread"))
            .collect();
        eprintln!(
            "parallel 3x {:?} (first output samples={})",
            started.elapsed(),
            outputs[0].len()
        );
    }
}
