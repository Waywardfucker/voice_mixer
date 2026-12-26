use crate::ai_models::{normalize_presets, ModelPreset};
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
        Self {
            label: String::new(),
            exe: String::new(),
            enabled: true,
            volume: 0.8,
            delay_ms: 0.0,
        }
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
    Ok(v.into_iter()
        .map(|e| match e {
            MicEntry::Name(n) => MicCfg {
                name: n,
                legacy: true,
                ..Default::default()
            },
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

/// Один голос (пресет смены голоса). Стандартные голоса есть всегда, их можно править и сбросить к значениям по умолчанию.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct VoiceCfg {
    /// Стабильный идентификатор («robot», «user-1»)
    pub id: String,
    pub name: String,
    /// Стандартный голос, к значениям которого возвращает «Сбросить» (пусто — нейтральные значения)
    pub base: String,
    /// Стандартный голос (нельзя удалить и переименовать)
    pub builtin: bool,
    // высота и тембр
    pub pitch_st: f32,
    pub autotune: bool,
    /// Тоника: 0 = До (C) … 11 = Си (B)
    pub at_key: u8,
    /// 0 — хроматическая, 1 — мажор, 2 — минор
    pub at_scale: u8,
    pub at_speed_ms: f32,
    pub at_strength: f32,
    pub vibrato_hz: f32,
    pub vibrato_cents: f32,
    pub tone_low_db: f32,
    pub tone_mid_db: f32,
    pub tone_high_db: f32,
    // эффекты
    pub robot_hz: f32,
    pub robot_mix: f32,
    pub comb_ms: f32,
    pub comb_fb: f32,
    pub crush_div: f32,
    pub crush_bits: f32,
    pub hp_hz: f32,
    pub lp_hz: f32,
    pub drive_db: f32,
    pub trem_hz: f32,
    pub trem_depth: f32,
    pub noise_db: f32,
    pub noise_speaking: bool,
    pub beeps: bool,
    /// Количество реверберации и хорусного отражения, 0–1.
    pub space: f32,
    /// Глубина коротких цифровых провалов, 0–1.
    pub glitch: f32,
    // итог
    pub wet: f32,
    pub out_db: f32,
}

impl Default for VoiceCfg {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "Новый голос".into(),
            base: String::new(),
            builtin: false,
            pitch_st: 0.0,
            autotune: false,
            at_key: 0,
            at_scale: 0,
            at_speed_ms: 25.0,
            at_strength: 1.0,
            vibrato_hz: 0.0,
            vibrato_cents: 0.0,
            tone_low_db: 0.0,
            tone_mid_db: 0.0,
            tone_high_db: 0.0,
            robot_hz: 0.0,
            robot_mix: 0.0,
            comb_ms: 0.0,
            comb_fb: 0.0,
            crush_div: 1.0,
            crush_bits: 16.0,
            hp_hz: 0.0,
            lp_hz: 0.0,
            drive_db: 0.0,
            trem_hz: 0.0,
            trem_depth: 0.0,
            noise_db: -90.0,
            noise_speaking: true,
            beeps: false,
            space: 0.0,
            glitch: 0.0,
            wet: 1.0,
            out_db: 0.0,
        }
    }
}

fn std_voice(id: &str, name: &str) -> VoiceCfg {
    VoiceCfg {
        id: id.into(),
        name: name.into(),
        base: id.into(),
        builtin: true,
        ..Default::default()
    }
}

/// Стандартные голоса.
pub fn default_voices() -> Vec<VoiceCfg> {
    vec![
        VoiceCfg {
            autotune: true,
            at_speed_ms: 12.0,
            ..std_voice("autotune", "Autotune")
        },
        VoiceCfg {
            pitch_st: -3.5,
            tone_low_db: 3.0,
            tone_high_db: -1.5,
            ..std_voice("male", "Male")
        },
        VoiceCfg {
            pitch_st: 4.0,
            tone_low_db: -3.0,
            tone_high_db: 2.5,
            ..std_voice("female", "Female")
        },
        VoiceCfg {
            pitch_st: 8.0,
            tone_low_db: -4.0,
            tone_mid_db: 2.0,
            tone_high_db: 3.0,
            ..std_voice("baby", "Baby")
        },
        VoiceCfg {
            hp_hz: 500.0,
            lp_hz: 3200.0,
            drive_db: 12.0,
            tone_mid_db: 4.0,
            out_db: -3.0,
            ..std_voice("megaphone", "Megaphone")
        },
        VoiceCfg {
            robot_hz: 60.0,
            robot_mix: 0.7,
            comb_ms: 8.0,
            comb_fb: 0.5,
            lp_hz: 6000.0,
            out_db: -2.0,
            ..std_voice("robot", "Robot")
        },
        VoiceCfg {
            pitch_st: -9.0,
            tone_low_db: 5.0,
            tone_high_db: -4.0,
            lp_hz: 4500.0,
            drive_db: 6.0,
            trem_hz: 38.0,
            trem_depth: 0.35,
            ..std_voice("monster", "Monster")
        },
        VoiceCfg {
            pitch_st: -1.0,
            vibrato_hz: 5.2,
            vibrato_cents: 22.0,
            trem_hz: 5.2,
            trem_depth: 0.18,
            tone_low_db: -2.0,
            tone_high_db: -3.0,
            hp_hz: 150.0,
            lp_hz: 5500.0,
            ..std_voice("elder", "Elder")
        },
        VoiceCfg {
            pitch_st: -2.0,
            hp_hz: 350.0,
            lp_hz: 3000.0,
            crush_div: 3.0,
            crush_bits: 10.0,
            drive_db: 14.0,
            tone_mid_db: 3.0,
            beeps: true,
            out_db: -3.0,
            ..std_voice("metrocop", "Metrocop HL2")
        },
        VoiceCfg {
            pitch_st: 2.5,
            hp_hz: 380.0,
            lp_hz: 7300.0,
            tone_low_db: -9.0,
            vibrato_hz: 3.2,
            vibrato_cents: 26.0,
            comb_ms: 18.0,
            comb_fb: 0.35,
            space: 0.22,
            out_db: -3.0,
            ..std_voice("ghost", "Призрак")
        },
        VoiceCfg {
            pitch_st: -4.5,
            hp_hz: 145.0,
            lp_hz: 3600.0,
            tone_mid_db: 4.0,
            robot_hz: 72.0,
            robot_mix: 0.25,
            comb_ms: 5.5,
            comb_fb: 0.37,
            drive_db: 10.0,
            out_db: -5.0,
            ..std_voice("power_armor", "Космодесант")
        },
        VoiceCfg {
            hp_hz: 290.0,
            lp_hz: 2600.0,
            tone_mid_db: 5.0,
            drive_db: 8.0,
            trem_hz: 4.4,
            trem_depth: 0.09,
            out_db: -4.0,
            ..std_voice("retro_radio", "Ретро-радио")
        },
        VoiceCfg {
            crush_div: 12.0,
            crush_bits: 8.0,
            hp_hz: 240.0,
            lp_hz: 4100.0,
            drive_db: 6.0,
            glitch: 0.65,
            out_db: -4.0,
            ..std_voice("lag_mic", "Лагающий микро")
        },
        VoiceCfg {
            pitch_st: -7.0,
            hp_hz: 175.0,
            lp_hz: 2850.0,
            tone_high_db: -5.0,
            robot_hz: 43.0,
            robot_mix: 0.16,
            crush_bits: 12.0,
            out_db: -2.0,
            ..std_voice("anonymous", "Аноним")
        },
        VoiceCfg {
            pitch_st: -3.0,
            tone_low_db: 4.0,
            lp_hz: 6400.0,
            vibrato_hz: 0.8,
            vibrato_cents: 12.0,
            space: 0.78,
            wet: 0.9,
            out_db: -3.0,
            ..std_voice("heavenly_voice", "Глас с небес")
        },
        VoiceCfg {
            pitch_st: -2.0,
            hp_hz: 55.0,
            lp_hz: 950.0,
            tone_low_db: 3.0,
            vibrato_hz: 1.8,
            vibrato_cents: 44.0,
            comb_ms: 27.0,
            comb_fb: 0.29,
            trem_hz: 2.3,
            trem_depth: 0.34,
            space: 0.19,
            ..std_voice("bathyscaphe", "Батискаф")
        },
    ]
}

/// Значения стандартного голоса по умолчанию.
pub fn default_voice(id: &str) -> Option<VoiceCfg> {
    default_voices().into_iter().find(|v| v.id == id)
}

fn previous_default_noise(id: &str) -> Option<f32> {
    match id {
        "elder" => Some(-46.0),
        "metrocop" => Some(-36.0),
        "ghost" => Some(-32.0),
        "retro_radio" => Some(-42.0),
        _ => None,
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
        Self {
            action: "toggle_mic_mute".into(),
            key: String::new(),
        }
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
    /// Использовать системную рамку окна вместо встроенной тематической.
    pub native_window_frame: bool,
    pub interface_font: String,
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
    /// Отправлять агрегированный счётчик запусков по версии и ОС.
    pub telemetry_enabled: bool,
    /// Последний UTC-день, когда отправлялась версия приложения.
    pub telemetry_last_day: String,
    /// ID уведомлений, уже просмотренных на этом устройстве.
    pub notification_read_ids: Vec<i64>,
    /// Смена голоса включена
    pub voice_enabled: bool,
    /// Идентификатор выбранного голоса
    pub voice_active: String,
    pub voices: Vec<VoiceCfg>,
    /// Отдельные настройки-пресеты для каждой локальной ИИ-модели.
    pub ai_model_presets: Vec<ModelPreset>,
    /// Включить преобразование голоса выбранной локальной ИИ-моделью.
    pub ai_voice_enabled: bool,
    /// ID выбранной модели из каталога моделей пользователя.
    pub ai_voice_model: String,
    /// Пользовательская папка установленных ИИ-моделей. Пусто — папка по умолчанию.
    pub ai_models_dir: String,
    /// ID пресета, применяемого к выбранной ИИ-модели.
    pub ai_voice_preset: String,
    /// «ask» — спрашивать перед установкой, «auto» — устанавливать автоматически (только при совпадении контрольной суммы)
    pub update_mode: String,
    pub sounds: Vec<SoundCfg>,
    pub binds: Vec<BindCfg>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output: default_output_name().into(),
            mics: vec![MicCfg::default()],
            apps: default_apps(),
            running: true,
            tray_on_close: true,
            monitor_on: false,
            monitor_device: String::new(),
            monitor_volume: 0.7,
            theme: "Фиолет".into(),
            native_window_frame: false,
            interface_font: String::new(),
            pad_volume: 1.0,
            pad_exclusive: false,
            pad_allow_bare: false,
            pad_default_volume: 1.0,
            pad_view: "Плитки".into(),
            pad_per_page: 24,
            update_check: true,
            telemetry_enabled: true,
            telemetry_last_day: String::new(),
            notification_read_ids: Vec::new(),
            voice_enabled: false,
            voice_active: "robot".into(),
            voices: default_voices(),
            ai_model_presets: Vec::new(),
            ai_voice_enabled: false,
            ai_voice_model: String::new(),
            ai_models_dir: String::new(),
            ai_voice_preset: String::new(),
            update_mode: "ask".into(),
            sounds: vec![],
            binds: vec![],
        }
    }
}

#[cfg(windows)]
fn default_output_name() -> &'static str {
    "Line 2"
}

#[cfg(target_os = "linux")]
fn default_output_name() -> &'static str {
    "voice_mixer"
}

#[cfg(not(any(windows, target_os = "linux")))]
fn default_output_name() -> &'static str {
    ""
}

#[cfg(windows)]
fn default_apps() -> Vec<AppCfg> {
    vec![
        AppCfg {
            label: "Яндекс Браузер".into(),
            exe: "browser.exe".into(),
            ..Default::default()
        },
        AppCfg {
            label: "Яндекс Музыка".into(),
            exe: "Яндекс Музыка.exe".into(),
            ..Default::default()
        },
    ]
}

#[cfg(not(windows))]
fn default_apps() -> Vec<AppCfg> {
    Vec::new()
}

impl Config {
    fn base_dir() -> PathBuf {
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
            c.mics.push(MicCfg {
                legacy: true,
                ..Default::default()
            });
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
        // стандартные голоса есть всегда (в порядке по умолчанию, перед пользовательскими)
        let mut front: Vec<VoiceCfg> = Vec::new();
        for d in default_voices() {
            match self.voices.iter().position(|v| v.id == d.id) {
                Some(i) => front.push(self.voices.remove(i)),
                None => front.push(d),
            }
        }
        for v in front.iter_mut() {
            v.builtin = true;
            if previous_default_noise(&v.id)
                .is_some_and(|previous| (v.noise_db - previous).abs() < 0.01)
            {
                v.noise_db = -90.0;
            }
        }
        front.extend(self.voices.drain(..));
        self.voices = front;
        if !self.voices.iter().any(|v| v.id == self.voice_active) {
            self.voice_active = self
                .voices
                .first()
                .map(|v| v.id.clone())
                .unwrap_or_default();
        }
        normalize_presets(&mut self.ai_model_presets);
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
            // Атомарная запись не оставляет обрезанный config.toml после сбоя питания.
            let tmp = p.with_extension("toml.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &p).or_else(|_| {
                    let _ = std::fs::remove_file(&p);
                    std::fs::rename(&tmp, &p)
                });
            }
        }
    }

    /// Каталог раздельно устанавливаемых ИИ-моделей по умолчанию.
    pub fn default_ai_models_dir() -> PathBuf {
        Self::base_dir().join("models").join("ai-voices")
    }

    /// Активная папка моделей с учётом пользовательской настройки.
    pub fn ai_models_path(&self) -> PathBuf {
        let custom = self.ai_models_dir.trim();
        if custom.is_empty() {
            Self::default_ai_models_dir()
        } else {
            PathBuf::from(custom)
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
                            p.file_stem()
                                .and_then(|s| s.to_str())
                                .map(|s| s.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_voices_default_to_noise_off() {
        assert!(default_voices().iter().all(|voice| voice.noise_db == -90.0));
    }

    #[test]
    fn default_uses_custom_window_frame() {
        assert!(!Config::default().native_window_frame);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_defaults_use_pipewire_output_and_no_windows_apps() {
        let config = Config::default();
        assert_eq!(config.output, "voice_mixer");
        assert!(config.apps.is_empty());
    }

    #[test]
    fn old_config_defaults_to_custom_window_frame() {
        let config = Config::from_toml_str("output = 'Line 2'").unwrap();
        assert!(!config.native_window_frame);
        assert!(config.telemetry_enabled);
        assert!(config.telemetry_last_day.is_empty());
        assert!(config.notification_read_ids.is_empty());
        assert!(config.ai_model_presets.is_empty());
    }

    #[test]
    fn normalize_updates_old_preset_noise_without_touching_custom_values() {
        let mut config = Config::default();
        let elder = config
            .voices
            .iter_mut()
            .find(|voice| voice.id == "elder")
            .unwrap();
        elder.noise_db = -46.0;
        let ghost = config
            .voices
            .iter_mut()
            .find(|voice| voice.id == "ghost")
            .unwrap();
        ghost.noise_db = -28.0;

        let normalized = config.normalize();
        let elder = normalized
            .voices
            .iter()
            .find(|voice| voice.id == "elder")
            .unwrap();
        let ghost = normalized
            .voices
            .iter()
            .find(|voice| voice.id == "ghost")
            .unwrap();
        assert_eq!(elder.noise_db, -90.0);
        assert_eq!(ghost.noise_db, -28.0);
    }
}
