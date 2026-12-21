use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct UsageSnapshot {
    pub collection_started: String,
    pub years: std::collections::HashMap<i32, YearUsage>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct YearUsage {
    pub sound_playbacks: u64,
    pub sounds: Vec<SoundUsage>,
    pub voices: Vec<VoiceUsage>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SoundUsage {
    pub id: u64,
    pub name: String,
    pub playbacks: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct VoiceUsage {
    pub id: String,
    pub processed_seconds: u64,
    pub activations: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatsEvent {
    SoundStarted { id: u64, name: String, year: i32 },
    VoiceProcessed { id: String, seconds: u64, year: i32 },
    VoiceActivated { id: String, year: i32 },
}

enum Message {
    Event(StatsEvent),
    #[allow(dead_code)] // Used by the storage tests to wait for pending writes.
    Flush(SyncSender<Result<(), String>>),
}

pub struct StatsRecorder {
    sender: Sender<Message>,
    snapshot: Arc<RwLock<UsageSnapshot>>,
}

impl StatsRecorder {
    pub fn open() -> io::Result<Self> {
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
        Self::open_at(base.join("VoiceMixer").join("year_stats.json"))
    }

    pub(crate) fn open_at(path: PathBuf) -> io::Result<Self> {
        let mut snapshot = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => UsageSnapshot::default(),
            Err(error) => return Err(error),
        };
        if snapshot.collection_started.is_empty() {
            snapshot.collection_started = chrono::Local::now().format("%Y-%m-%d").to_string();
        }
        let snapshot = Arc::new(RwLock::new(snapshot));
        persist_snapshot(&path, &snapshot.read().unwrap_or_else(|e| e.into_inner()))?;

        let worker_snapshot = Arc::clone(&snapshot);
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("year-stats".into())
            .spawn(move || run_writer(receiver, worker_snapshot, path))?;
        Ok(Self { sender, snapshot })
    }

    pub fn record_sound_started(&self, id: u64, name: String, year: i32) {
        let _ = self
            .sender
            .send(Message::Event(StatsEvent::SoundStarted { id, name, year }));
    }

    pub fn record_voice_processed(&self, id: String, seconds: u64, year: i32) {
        if seconds == 0 {
            return;
        }
        let _ = self.sender.send(Message::Event(StatsEvent::VoiceProcessed {
            id,
            seconds,
            year,
        }));
    }

    pub fn record_voice_activated(&self, id: String, year: i32) {
        let _ = self
            .sender
            .send(Message::Event(StatsEvent::VoiceActivated { id, year }));
    }

    pub fn snapshot(&self, year: i32) -> YearUsage {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .years
            .get(&year)
            .cloned()
            .unwrap_or_default()
    }

    pub fn collection_started(&self) -> String {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .collection_started
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn flush(&self) -> Result<(), String> {
        let (sender, receiver) = mpsc::sync_channel(0);
        self.sender
            .send(Message::Flush(sender))
            .map_err(|error| error.to_string())?;
        receiver.recv().map_err(|error| error.to_string())?
    }
}

fn run_writer(receiver: Receiver<Message>, snapshot: Arc<RwLock<UsageSnapshot>>, path: PathBuf) {
    loop {
        let first = match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(message) => message,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        let mut dirty = false;
        let mut flushes = Vec::new();
        collect_message(first, &snapshot, &mut dirty, &mut flushes);
        while let Ok(message) = receiver.try_recv() {
            collect_message(message, &snapshot, &mut dirty, &mut flushes);
        }

        if dirty || !flushes.is_empty() {
            let result =
                persist_snapshot(&path, &snapshot.read().unwrap_or_else(|e| e.into_inner()))
                    .map_err(|error| error.to_string());
            for flush in flushes {
                let _ = flush.send(result.clone());
            }
        }
    }
}

fn collect_message(
    message: Message,
    snapshot: &RwLock<UsageSnapshot>,
    dirty: &mut bool,
    flushes: &mut Vec<SyncSender<Result<(), String>>>,
) {
    match message {
        Message::Event(event) => {
            apply_event(
                &mut snapshot.write().unwrap_or_else(|e| e.into_inner()),
                event,
            );
            *dirty = true;
        }
        Message::Flush(sender) => flushes.push(sender),
    }
}

fn apply_event(snapshot: &mut UsageSnapshot, event: StatsEvent) {
    match event {
        StatsEvent::SoundStarted { id, name, year } => {
            let usage = snapshot.years.entry(year).or_default();
            usage.sound_playbacks += 1;
            match usage.sounds.iter_mut().find(|sound| sound.id == id) {
                Some(sound) => sound.playbacks += 1,
                None => usage.sounds.push(SoundUsage {
                    id,
                    name,
                    playbacks: 1,
                }),
            }
        }
        StatsEvent::VoiceProcessed { id, seconds, year } => {
            let voice = voice_entry(snapshot.years.entry(year).or_default(), id);
            voice.processed_seconds += seconds;
        }
        StatsEvent::VoiceActivated { id, year } => {
            let voice = voice_entry(snapshot.years.entry(year).or_default(), id);
            voice.activations += 1;
        }
    }
}

fn voice_entry(usage: &mut YearUsage, id: String) -> &mut VoiceUsage {
    let index = usage.voices.iter().position(|voice| voice.id == id);
    if let Some(index) = index {
        return &mut usage.voices[index];
    }
    usage.voices.push(VoiceUsage {
        id,
        processed_seconds: 0,
        activations: 0,
    });
    usage.voices.last_mut().unwrap()
}

fn persist_snapshot(path: &Path, snapshot: &UsageSnapshot) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(snapshot)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut file = File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_path() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("voice-mixer-stats-{}-{stamp}", std::process::id()))
            .join("stats.json")
    }

    #[test]
    fn missing_file_starts_empty() {
        let path = test_path();
        let recorder = StatsRecorder::open_at(path.clone()).unwrap();
        assert_eq!(recorder.snapshot(2026), YearUsage::default());
        assert!(!recorder.collection_started().is_empty());
        drop(recorder);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn round_trip_preserves_sound_and_voice_totals() {
        let path = test_path();
        let recorder = StatsRecorder::open_at(path.clone()).unwrap();
        recorder.record_sound_started(7, "Кнопка".into(), 2026);
        recorder.record_voice_processed("robot".into(), 12, 2026);
        recorder.record_voice_activated("robot".into(), 2026);
        recorder.flush().unwrap();
        drop(recorder);

        let reopened = StatsRecorder::open_at(path.clone()).unwrap();
        let year = reopened.snapshot(2026);
        assert_eq!(year.sound_playbacks, 1);
        assert_eq!(year.sounds[0].name, "Кнопка");
        assert_eq!(year.voices[0].processed_seconds, 12);
        assert_eq!(year.voices[0].activations, 1);
        drop(reopened);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn renamed_sound_keeps_first_recorded_name() {
        let path = test_path();
        let recorder = StatsRecorder::open_at(path.clone()).unwrap();
        recorder.record_sound_started(7, "Старое имя".into(), 2026);
        recorder.record_sound_started(7, "Новое имя".into(), 2026);
        recorder.flush().unwrap();
        let year = recorder.snapshot(2026);
        assert_eq!(year.sounds.len(), 1);
        assert_eq!(year.sounds[0].name, "Старое имя");
        assert_eq!(year.sounds[0].playbacks, 2);
        drop(recorder);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn save_replaces_existing_stats_without_leaving_temporary_file() {
        let path = test_path();
        let recorder = StatsRecorder::open_at(path.clone()).unwrap();
        recorder.record_sound_started(1, "Первый".into(), 2026);
        recorder.flush().unwrap();
        recorder.record_sound_started(2, "Второй".into(), 2026);
        recorder.flush().unwrap();
        assert!(path.exists());
        assert!(!path.with_extension("json.tmp").exists());
        drop(recorder);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
