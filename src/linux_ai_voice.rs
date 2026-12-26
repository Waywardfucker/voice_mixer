//! Linux backend for local RVC voice conversion.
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
use std::path::PathBuf;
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
        .expect("failed to start Linux AI voice worker");
    AiSender { queue }
}

struct LoadState {
    pipeline: Option<RvcPipeline>,
    backend: &'static str,
    target: Option<(PathBuf, usize)>,
    last_attempt: Option<Instant>,
}

impl LoadState {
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
            Ok((next, backend)) => {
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
                source.set_ai_status(format!(
                    "ИИ-голос работает на {} · задержка увеличена",
                    self.backend
                ));
                true
            }
            Err(error) => {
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
                let result = load
                    .pipeline
                    .as_ref()
                    .expect("pipeline checked above")
                    .infer(&mono, 48_000);
                if source.ai_voice_revision() != revision {
                    // The user changed the model or preset while inference was running.
                    continue;
                }
                match result {
                    Ok(mut converted) => {
                        if dropped > 0 {
                            previous_tail = None;
                            source.set_ai_status(format!(
                                "ИИ-голос работает на {} · очередь отстаёт, старые блоки пропущены",
                                load.backend
                            ));
                        } else {
                            source.set_ai_status(format!(
                                "ИИ-голос работает на {} · задержка увеличена",
                                load.backend
                            ));
                        }
                        apply_rms_match(&mono, &mut converted, config.rms_mix_rate);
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
            }
        }
    }
}

fn load_pipeline(config: &AiVoiceConfig) -> Result<(RvcPipeline, &'static str), String> {
    load_pipeline_with_backend(config, true)
}

fn load_pipeline_with_backend(
    config: &AiVoiceConfig,
    prefer_vulkan: bool,
) -> Result<(RvcPipeline, &'static str), String> {
    let manifest = ai_models::validate_model_dir(&config.model_dir)?;
    if manifest.engine != ENGINE_MAOLAN_RVC {
        return Err("пакет использует неподдерживаемый формат для Linux".into());
    }
    let base = RvcConfig {
        backend: BackendChoice::Vulkan,
        burnpack_path: Some(config.model_dir.join("generator.bpk")),
        hubert_path: Some(config.model_dir.join("hubert_v2.bpk")),
        rmvpe_path: Some(config.model_dir.join("rmvpe.bpk")),
        speaker_id: config.speaker_id,
        target_sr: 48_000,
        pitch_shift_semitones: 0,
        rms_mix_rate: 0.0,
        ..RvcConfig::default()
    };

    if !prefer_vulkan {
        return RvcPipeline::new(RvcConfig {
            backend: BackendChoice::Cpu,
            ..base
        })
        .map(|pipeline| (pipeline, "CPU"))
        .map_err(|error| format!("CPU: {error}"));
    }

    match RvcPipeline::new(base.clone()) {
        Ok(pipeline) => Ok((pipeline, "Vulkan")),
        Err(gpu_error) => {
            let cpu = RvcConfig {
                backend: BackendChoice::Cpu,
                ..base
            };
            RvcPipeline::new(cpu)
                .map(|pipeline| (pipeline, "CPU"))
                .map_err(|cpu_error| format!("Vulkan: {gpu_error}; CPU: {cpu_error}"))
        }
    }
}

fn apply_rms_match(input: &[f32], output: &mut [f32], amount: f32) {
    let amount = amount.clamp(0.0, 1.0);
    if amount == 0.0 || input.is_empty() || output.is_empty() {
        return;
    }
    let rms = |samples: &[f32]| {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    };
    let input_rms = rms(input);
    let output_rms = rms(output);
    if output_rms > 1.0e-7 {
        let gain = (input_rms / output_rms).powf(amount).clamp(0.1, 10.0);
        output.iter_mut().for_each(|sample| *sample *= gain);
    }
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
        let (pipeline, backend) =
            load_pipeline_with_backend(&config, prefer_vulkan).expect("load local RVC pipeline");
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
}
