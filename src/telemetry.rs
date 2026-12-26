use std::collections::HashMap;
use std::thread;
use std::time::{Duration, Instant};

pub const METRICS_URL: &str = "https://waywardfucker.waywardfckr.workers.dev/api/metrics";
const FLUSH_INTERVAL: Duration = Duration::from_secs(45);

const FEATURES: &[&str] = &[
    "mixer",
    "microphone",
    "noise_filter",
    "voice_effects",
    "soundpad",
    "hotkeys",
    "monitoring",
    "profiles",
    "updates",
    "notifications",
    "donations",
];

const ERROR_CODES: &[&str] = &[
    "audio_input_unavailable",
    "audio_output_unavailable",
    "pipewire_unavailable",
    "sound_decode_failed",
    "update_failed",
    "notification_feed_failed",
];

const COUNTER_NAMES: &[&str] = &[
    "mixer_seconds",
    "sounds_played",
    "voice_seconds",
    "voice_activations",
    "profiles_saved",
    "voice_presets_created",
    "soundpad_clips_added",
    "hotkey_bindings_set",
    "theme_switches",
    "font_switches",
    "ai_models_installed",
    "ai_presets_created",
];

pub struct Reporter {
    attempted_day: Option<String>,
    pending_features: HashMap<&'static str, u32>,
    pending_errors: HashMap<&'static str, u32>,
    pending_counters: HashMap<&'static str, u64>,
    last_flush: Option<Instant>,
}

impl Reporter {
    pub fn new(last_day: &str) -> Self {
        Self {
            attempted_day: (!last_day.is_empty()).then(|| last_day.to_owned()),
            pending_features: HashMap::new(),
            pending_errors: HashMap::new(),
            pending_counters: HashMap::new(),
            last_flush: None,
        }
    }

    pub fn record_feature(&mut self, name: &'static str) {
        if FEATURES.contains(&name) {
            let count = self.pending_features.entry(name).or_default();
            *count = count.saturating_add(1).min(20_000);
        }
    }

    pub fn record_error(&mut self, code: &'static str) {
        if ERROR_CODES.contains(&code) {
            let count = self.pending_errors.entry(code).or_default();
            *count = count.saturating_add(1).min(100);
        }
    }

    pub fn record_counter(&mut self, name: &'static str, value: u64) {
        if value == 0 || !COUNTER_NAMES.contains(&name) {
            return;
        }
        let total = self.pending_counters.entry(name).or_default();
        *total = total.saturating_add(value).min(1_000_000_000);
    }

    /// Sends one daily version heartbeat plus coarse feature/error categories.
    pub fn send_if_due(&mut self, enabled: bool, session_token: &str) -> Option<String> {
        if !enabled || session_token.is_empty() {
            return None;
        }

        let day = chrono::Utc::now().date_naive().to_string();
        let daily_due = self.attempted_day.as_deref() != Some(day.as_str());
        let has_events = !self.pending_features.is_empty()
            || !self.pending_errors.is_empty()
            || !self.pending_counters.is_empty();
        let flush_due = self
            .last_flush
            .is_none_or(|last| last.elapsed() >= FLUSH_INTERVAL);
        if !daily_due && (!has_events || !flush_due) {
            return None;
        }

        let features: Vec<_> = self
            .pending_features
            .iter()
            .map(|(name, count)| serde_json::json!({"name": name, "count": count}))
            .collect();
        let errors: Vec<_> = self
            .pending_errors
            .iter()
            .map(|(code, count)| serde_json::json!({"code": code, "count": count}))
            .collect();
        let counters: Vec<_> = self
            .pending_counters
            .iter()
            .map(|(name, value)| serde_json::json!({"name": name, "value": value}))
            .collect();
        let payload = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": platform_label(),
            "features": features,
            "errors": errors,
            "counters": counters,
        })
        .to_string();

        let session_token = session_token.to_owned();
        let started = thread::Builder::new()
            .name("usage-counter".into())
            .spawn(move || {
                let _ = crate::net::request_with_retry(|| {
                    crate::net::agent()
                        .post(METRICS_URL)
                        .timeout(Duration::from_secs(8))
                        .set("authorization", &format!("Bearer {session_token}"))
                        .set("content-type", "application/json")
                        .send_string(&payload)
                });
            });

        if started.is_ok() {
            self.pending_features.clear();
            self.pending_errors.clear();
            self.pending_counters.clear();
            self.last_flush = Some(Instant::now());
            if daily_due {
                self.attempted_day = Some(day.clone());
                return Some(day);
            }
        }
        None
    }
}

fn platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_allowlists_exclude_free_form_error_content() {
        assert!(FEATURES.contains(&"voice_effects"));
        assert!(COUNTER_NAMES.contains(&"sounds_played"));
        assert!(ERROR_CODES.contains(&"audio_input_unavailable"));
        assert!(!ERROR_CODES.contains(&"C:\\Users\\name\\recording.wav"));
    }

    #[test]
    fn version_metrics_use_only_a_supported_platform_label() {
        assert!(matches!(platform_label(), "windows" | "linux" | "other"));
        assert!(!METRICS_URL.contains("github.com"));
    }
}
