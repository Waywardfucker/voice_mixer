use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct AppCfg {
    pub label: String,
    pub exe: String,
    pub enabled: bool,
    pub volume: f32,
    pub delay_ms: f32,
}

impl Default for AppCfg {
    fn default() -> Self {
        Self { label: String::new(), exe: String::new(), enabled: true, volume: 0.8, delay_ms: 0.0 }
    }
}

/// Один микрофон со своими настройками.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct MicCfg {
    /// Часть имени устройства. Пусто — микрофон Windows по умолчанию (кабель вывода пропускается).
    pub name: String,
    /// Своё название (необязательно)
    pub label: String,
    /// Участвует в выборе (выключенный микрофон пропускается)
    pub enabled: bool,
    pub volume: f32,
    pub delay_ms: f32,
    pub muted: bool,
    /// Усиление на входе, дБ
    pub input_gain_db: f32,
    pub invert_phase: bool,
    pub mono: bool,
    /// Фильтр низких частот (убирает гул, «бубнёж» и стук по столу)
    pub hpf_on: bool,
    pub hpf_hz: f32,
    /// false — 12 дБ/окт, true — 24 дБ/окт
    pub hpf_steep: bool,
    /// Шумоподавление (RNNoise)
    pub denoise_on: bool,
    pub denoise_amount: f32,
    /// Два прохода RNNoise подряд: сильнее подавляет шум
    pub denoise_strong: bool,
    /// Гейт по вероятности голоса (VAD из RNNoise)
    pub gate_on: bool,
    pub gate_threshold: f32,
    pub gate_hold_ms: f32,
    pub gate_depth_db: f32,
    pub gate_attack_ms: f32,
    pub gate_release_ms: f32,
    /// Гейт по уровню сигнала
    pub lgate_on: bool,
    pub lgate_threshold_db: f32,
    pub lgate_hold_ms: f32,
    pub lgate_depth_db: f32,
    /// Трёхполосный эквалайзер
    pub eq_on: bool,
    pub eq_low_db: f32,
    pub eq_mid_db: f32,
    pub eq_high_db: f32,
    /// Компрессор
    pub comp_on: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_attack_ms: f32,
    pub comp_release_ms: f32,
    pub comp_makeup_db: f32,
    /// Служебное: запись создана из старого формата конфига (имя без своих настроек)
    #[serde(skip)]
    pub legacy: bool,
}

impl Default for MicCfg {
    fn default() -> Self {
        Self {
            name: String::new(),
            label: String::new(),
            enabled: true,
            volume: 1.0,
            delay_ms: 0.0,
            muted: false,
            input_gain_db: 0.0,
            invert_phase: false,
            mono: false,
            hpf_on: false,
            hpf_hz: 80.0,
            hpf_steep: false,
            denoise_on: false,
            denoise_amount: 1.0,
            denoise_strong: false,
            gate_on: false,
            gate_threshold: 0.5,
            gate_hold_ms: 200.0,
            gate_depth_db: 40.0,
            gate_attack_ms: 3.0,
            gate_release_ms: 50.0,
            lgate_on: false,
            lgate_threshold_db: -45.0,
            lgate_hold_ms: 150.0,
            lgate_depth_db: 40.0,
            eq_on: false,
            eq_low_db: 0.0,
            eq_mid_db: 0.0,
            eq_high_db: 0.0,
            comp_on: false,
            comp_threshold_db: -18.0,
            comp_ratio: 3.0,
            comp_attack_ms: 10.0,
            comp_release_ms: 120.0,
            comp_makeup_db: 0.0,
            legacy: false,
        }
    }
}

impl MicCfg {
    /// Название для списка: своё, иначе часть имени устройства, иначе «по умолчанию».
    pub fn title(&self) -> String {
        if !self.label.trim().is_empty() {
            self.label.trim().to_string()
        } else if !self.name.trim().is_empty() {
            self.name.trim().to_string()
        } else {
            "Микрофон по умолчанию".to_string()
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MicEntry {
    Name(String),
    Full(MicCfg),
}

/// Читает и новый формат (таблицы `[[mics]]`), и старый (`mics = ["имя", ...]`).
fn de_mics<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<MicCfg>, D::Error> {
    let v: Vec<MicEntry> = Vec::deserialize(d)?;
    Ok(v
        .into_iter()
        .map(|e| match e {
            MicEntry::Name(n) => MicCfg { name: n, legacy: true, ..Default::default() },
            MicEntry::Full(m) => m,
        })
        .collect())
}

/// Настройки микрофона из старых версий лежали на верхнем уровне конфига.
#[derive(Deserialize, Default)]
#[serde(default)]
struct LegacyMic {
    mic_volume: Option<f32>,
    mic_delay_ms: Option<f32>,
    mic_muted: Option<bool>,
    denoise_on: Option<bool>,
    denoise_amount: Option<f32>,
    gate_on: Option<bool>,
    gate_threshold: Option<f32>,
    gate_hold_ms: Option<f32>,
    gate_depth_db: Option<f32>,
}

impl LegacyMic {
    fn apply(&self, m: &mut MicCfg) {
        if let Some(v) = self.mic_volume {
            m.volume = v;
        }
        if let Some(v) = self.mic_delay_ms {
            m.delay_ms = v;
        }
        if let Some(v) = self.mic_muted {
            m.muted = v;
        }
        if let Some(v) = self.denoise_on {
            m.denoise_on = v;
        }
        if let Some(v) = self.denoise_amount {
            m.denoise_amount = v;
        }
        if let Some(v) = self.gate_on {
            m.gate_on = v;
        }
        if let Some(v) = self.gate_threshold {
            m.gate_threshold = v;
        }
        if let Some(v) = self.gate_hold_ms {
            m.gate_hold_ms = v;
        }
        if let Some(v) = self.gate_depth_db {
            m.gate_depth_db = v;
        }
        m.legacy = false;
    }
}

/// Звук для Soundpad.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct SoundCfg {
    /// Стабильный номер звука: на него ссылаются бинды (не зависит от порядка в списке).
    pub id: u64,
    pub name: String,
    pub path: String,
    pub volume: f32,
    /// Зациклить: повторное нажатие бинда останавливает звук.
    pub looped: bool,
    /// Глобальный бинд, например «Ctrl+Alt+1». Пусто — без бинда.
    pub key: String,
    /// Группа для фильтра в списке звуков (пусто — без группы).
    pub group: String,
    /// None — как в настройках Soundpad, Some(true) — останавливает другие звуки,
    /// Some(false) — играет поверх остальных, не прерывая их.
    pub exclusive: Option<bool>,
}

impl Default for SoundCfg {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            path: String::new(),
            volume: 1.0,
            looped: false,
            key: String::new(),
            group: String::new(),
            exclusive: None,
        }
    }
}

/// Глобальный бинд на действие (выключить микрофон, переключить шумоподавление и т. д.).
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct BindCfg {
    pub action: String,
    pub key: String,
}

impl Default for BindCfg {
    fn default() -> Self {
        Self { action: "toggle_mic_mute".into(), key: String::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Часть имени устройства вывода (виртуальный кабель)
    pub output: String,
    /// Микрофоны по приоритету, у каждого свои настройки. Запись с пустым именем — микрофон Windows по умолчанию.
    #[serde(deserialize_with = "de_mics")]
    pub mics: Vec<MicCfg>,
    pub apps: Vec<AppCfg>,
    pub running: bool,
    pub tray_on_close: bool,
    /// Прослушивание итогового микса в отдельном устройстве (наушники)
    pub monitor_on: bool,
    pub monitor_device: String,
    pub monitor_volume: f32,
    /// Название темы оформления
    pub theme: String,
    /// Общая громкость Soundpad
    pub pad_volume: f32,
    /// Новый звук останавливает предыдущий (по умолчанию для всех звуков)
    pub pad_exclusive: bool,
    /// Разрешить бинды звуков без Ctrl/Alt/Shift
    pub pad_allow_bare: bool,
    /// Громкость, с которой добавляются новые звуки
    pub pad_default_volume: f32,
    /// Вид списка звуков: «Плитки» или «Список»
    pub pad_view: String,
    /// Сколько звуков на странице (0 — все)
    pub pad_per_page: u32,
    /// Проверять наличие новой версии на GitHub
    pub update_check: bool,
    /// «ask» — спрашивать перед установкой, «auto» — устанавливать автоматически (только при совпадении контрольной суммы)
    pub update_mode: String,
    pub sounds: Vec<SoundCfg>,
    pub binds: Vec<BindCfg>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output: "Line 2".into(),
            mics: vec![MicCfg::default()],
            apps: vec![
                AppCfg { label: "Яндекс Браузер".into(), exe: "browser.exe".into(), ..Default::default() },
                AppCfg { label: "Яндекс Музыка".into(), exe: "Яндекс Музыка.exe".into(), ..Default::default() },
            ],
            running: true,
            tray_on_close: true,
            monitor_on: false,
            monitor_device: String::new(),
            monitor_volume: 0.7,
            theme: "Фиолет".into(),
            pad_volume: 1.0,
            pad_exclusive: false,
            pad_allow_bare: false,
            pad_default_volume: 1.0,
            pad_view: "Плитки".into(),
            pad_per_page: 24,
            update_check: true,
            update_mode: "ask".into(),
            sounds: vec![],
            binds: vec![],
        }
    }
}

impl Config {
    fn base_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("VoiceMixer")
    }

    pub fn path() -> PathBuf {
        Self::base_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default().normalize();
        };
        match Self::parse_ex(&text) {
            Ok((cfg, migrated)) => {
                if migrated {
                    // конфиг старого формата: оставляем копию на случай отката на прежнюю версию
                    let bak = path.with_extension("toml.bak");
                    if !bak.exists() {
                        let _ = std::fs::write(&bak, &text);
                    }
                }
                cfg.normalize()
            }
            Err(_) => {
                // файл не удалось прочитать: сохраняем его копию, прежде чем он будет перезаписан настройками по умолчанию
                let bad = path.with_extension("toml.bad");
                if !bad.exists() {
                    let _ = std::fs::write(&bad, &text);
                }
                Self::default().normalize()
            }
        }
    }

    fn parse(s: &str) -> Result<Config, String> {
        Self::parse_ex(s).map(|(c, _)| c)
    }

    /// Разобрать конфиг. Вторым значением возвращается, был ли он в старом формате (с переносом настроек).
    fn parse_ex(s: &str) -> Result<(Config, bool), String> {
        let mut c: Config = toml::from_str(s).map_err(|e| e.to_string())?;
        let legacy: LegacyMic = toml::from_str(s).unwrap_or_default();
        let migrated = c.mics.is_empty() || c.mics.iter().any(|m| m.legacy);
        if c.mics.is_empty() {
            c.mics.push(MicCfg { legacy: true, ..Default::default() });
        }
        for m in c.mics.iter_mut().filter(|m| m.legacy) {
            legacy.apply(m);
        }
        Ok((c, migrated))
    }

    /// Назначить уникальные id звукам без номера (старые конфиги) или с повторяющимся номером.
    pub fn normalize(mut self) -> Self {
        if self.mics.is_empty() {
            self.mics.push(MicCfg::default());
        }
        let mut used = std::collections::HashSet::new();
        let mut next = self.sounds.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        for s in self.sounds.iter_mut() {
            if s.id == 0 || !used.insert(s.id) {
                s.id = next;
                next += 1;
                used.insert(s.id);
            }
        }
        self
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = toml::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }

    // ───────── экспорт / импорт ─────────

    pub fn to_toml_string(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }

    pub fn from_toml_str(s: &str) -> Result<Self, String> {
        Self::parse(s).map(|c| c.normalize())
    }

    // ───────── профили ─────────

    fn profiles_dir() -> PathBuf {
        Self::base_dir().join("profiles")
    }

    fn profile_path(name: &str) -> Option<PathBuf> {
        let clean: String = name
            .trim()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
            .collect();
        let clean = clean.trim().trim_matches('.').to_string();
        if clean.is_empty() {
            None
        } else {
            Some(Self::profiles_dir().join(format!("{clean}.toml")))
        }
    }

    pub fn list_profiles() -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(Self::profiles_dir())
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter_map(|e| {
                        let p = e.path();
                        if p.extension().and_then(|x| x.to_str()) == Some("toml") {
                            p.file_stem().and_then(|s| s.to_str()).map(|s| s.to_string())
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|s| s.to_lowercase());
        v
    }

    pub fn save_profile(&self, name: &str) -> Result<(), String> {
        let p = Self::profile_path(name).ok_or("введите имя профиля")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, self.to_toml_string()?).map_err(|e| e.to_string())
    }

    pub fn load_profile(name: &str) -> Result<Self, String> {
        let p = Self::profile_path(name).ok_or("неверное имя профиля")?;
        let s = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
        Self::from_toml_str(&s)
    }

    pub fn delete_profile(name: &str) {
        if let Some(p) = Self::profile_path(name) {
            let _ = std::fs::remove_file(p);
        }
    }
}
