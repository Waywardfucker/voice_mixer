#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai_models;
#[cfg(any(target_os = "linux", windows))]
mod ai_install;
mod auth;
mod config;
mod donate;
mod dsp;
mod engine;
mod fonts;
mod github_star;
#[cfg(any(target_os = "linux", windows))]
mod ai_voice;
mod net;
mod notifications;
#[cfg(target_os = "linux")]
mod pipewire_capture;
mod seasonal_time;
mod soundpad;
#[cfg(windows)]
mod start_menu;
mod support;
mod telemetry;
mod update;
mod voice;
mod winter_ui;
mod year_recap;
mod year_stats;

#[cfg(any(target_os = "linux", windows))]
fn install_directory_job(
    source: &std::path::Path,
    root: &std::path::Path,
    progress: &ai_models::SharedProgress,
) -> Result<ai_models::ModelManifest, String> {
    match ai_models::install_model_dir(source, root) {
        Err(_)
            if !source.join("model.json").is_file()
                && ai_models::find_raw_rvc_checkpoint(source).is_some() =>
        {
            ai_install::install_raw_rvc_folder(source, root, progress)
        }
        result => result,
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn install_directory_job(
    source: &std::path::Path,
    root: &std::path::Path,
    _progress: &ai_models::SharedProgress,
) -> Result<ai_models::ModelManifest, String> {
    ai_models::install_model_dir(source, root)
}

use chrono::Datelike;
use config::{AppCfg, BindCfg, Config, MicCfg, SoundCfg};
use eframe::egui::{
    self, vec2, Align, Color32, Layout, RichText, Rounding, Sense, Stroke, TextEdit,
};
use engine::Shared;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
#[cfg(windows)]
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    card: Color32,
    border: Color32,
    accent: Color32,
    accent_light: Color32,
    dim: Color32,
}

const fn pal_of(
    bg: [u8; 3],
    card: [u8; 3],
    border: [u8; 3],
    accent: [u8; 3],
    light: [u8; 3],
    dim: [u8; 3],
) -> Palette {
    Palette {
        bg: Color32::from_rgb(bg[0], bg[1], bg[2]),
        card: Color32::from_rgb(card[0], card[1], card[2]),
        border: Color32::from_rgb(border[0], border[1], border[2]),
        accent: Color32::from_rgb(accent[0], accent[1], accent[2]),
        accent_light: Color32::from_rgb(light[0], light[1], light[2]),
        dim: Color32::from_rgb(dim[0], dim[1], dim[2]),
    }
}

const THEMES: [(&str, Palette); 9] = [
    (
        "Фиолет",
        pal_of(
            [18, 22, 29],
            [27, 33, 42],
            [46, 55, 68],
            [124, 92, 255],
            [177, 162, 255],
            [145, 158, 174],
        ),
    ),
    (
        "Океан",
        pal_of(
            [12, 18, 26],
            [19, 28, 40],
            [36, 52, 72],
            [40, 150, 230],
            [120, 200, 255],
            [130, 150, 170],
        ),
    ),
    (
        "Лес",
        pal_of(
            [14, 20, 17],
            [21, 31, 26],
            [38, 58, 48],
            [52, 180, 110],
            [130, 225, 170],
            [135, 160, 145],
        ),
    ),
    (
        "Закат",
        pal_of(
            [22, 15, 17],
            [33, 22, 25],
            [62, 40, 46],
            [240, 110, 70],
            [255, 170, 130],
            [170, 145, 145],
        ),
    ),
    (
        "Неон",
        pal_of(
            [12, 23, 25],
            [19, 35, 38],
            [38, 62, 65],
            [55, 216, 193],
            [151, 245, 224],
            [153, 184, 181],
        ),
    ),
    (
        "Графит",
        pal_of(
            [18, 18, 18],
            [28, 28, 28],
            [52, 52, 52],
            [110, 122, 145],
            [190, 200, 220],
            [150, 150, 150],
        ),
    ),
    (
        "Янтарь",
        pal_of(
            [31, 23, 14],
            [48, 36, 22],
            [77, 57, 31],
            [220, 145, 48],
            [255, 202, 112],
            [180, 157, 119],
        ),
    ),
    (
        "Иней",
        pal_of(
            [17, 25, 42],
            [27, 39, 61],
            [49, 66, 94],
            [117, 161, 235],
            [177, 211, 255],
            [151, 174, 207],
        ),
    ),
    (
        "Новый год",
        pal_of(
            [9, 24, 22],
            [19, 42, 35],
            [47, 84, 68],
            [219, 82, 68],
            [255, 204, 112],
            [162, 184, 164],
        ),
    ),
];

static PAL: RwLock<Palette> = RwLock::new(THEMES[0].1);

fn pal() -> Palette {
    *PAL.read().unwrap()
}

fn set_theme(name: &str) {
    let p = THEMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, p)| *p)
        .unwrap_or(THEMES[0].1);
    *PAL.write().unwrap() = p;
}

fn effective_theme_name(selected: &str, moment: seasonal_time::LocalMoment) -> String {
    if seasonal_time::is_new_year_period(moment) {
        "Новый год".to_owned()
    } else {
        selected.to_owned()
    }
}

const GREEN: Color32 = Color32::from_rgb(70, 200, 120);
const YELLOW: Color32 = Color32::from_rgb(230, 190, 60);
const RED: Color32 = Color32::from_rgb(230, 80, 90);
const SIGNAL: Color32 = Color32::from_rgb(93, 218, 190);

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const PRESETS: [(&str, &str); 6] = [
    ("Яндекс Браузер", "browser.exe"),
    ("Яндекс Музыка", "Яндекс Музыка.exe"),
    ("Chrome", "chrome.exe"),
    ("Edge", "msedge.exe"),
    ("Firefox", "firefox.exe"),
    ("Spotify", "Spotify.exe"),
];

#[cfg(target_os = "linux")]
const PRESETS: [(&str, &str); 6] = [
    ("Firefox", "firefox"),
    ("Chromium", "chromium"),
    ("Google Chrome", "chrome"),
    ("VLC", "vlc"),
    ("Spotify", "spotify"),
    ("Discord", "discord"),
];

#[cfg(not(any(windows, target_os = "linux")))]
const PRESETS: [(&str, &str); 6] = [
    ("Firefox", "firefox"),
    ("Chromium", "chromium"),
    ("Google Chrome", "chrome"),
    ("VLC", "vlc"),
    ("Spotify", "spotify"),
    ("Discord", "discord"),
];

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    let startup_hidden = start_menu::launch_hidden();
    #[cfg(not(windows))]
    let startup_hidden = false;
    let start_in_tray = startup_hidden
        || (cfg!(windows) && std::env::args_os().skip(1).any(|arg| tray_launch_arg(&arg)));
    let after_update = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--after-update");
    if !acquire_single_instance(start_in_tray, after_update) {
        return Ok(());
    }
    #[cfg(windows)]
    start_menu::init();
    update::cleanup_old();
    let cfg = Config::load();
    cfg.save();

    let stats = year_stats::StatsRecorder::open().ok().map(Arc::new);
    let season_clock = Arc::new(seasonal_time::SeasonClock::new());
    set_theme(&effective_theme_name(
        &cfg.theme,
        season_clock.current_moment(),
    ));
    let shared = Shared::new_with_services(stats, season_clock);
    let resume_running = cfg.running;
    let mut runtime_cfg = cfg.clone();
    runtime_cfg.running = false;
    let tx = engine::spawn(shared.clone(), runtime_cfg.clone());

    VISIBLE.store(!start_in_tray, Ordering::Relaxed);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voice Mixer")
            .with_decorations(runtime_cfg.native_window_frame)
            .with_inner_size([1380.0, 900.0])
            .with_min_inner_size([760.0, 560.0])
            .with_icon(egui::IconData {
                rgba: icon_rgba(128),
                width: 128,
                height: 128,
            })
            .with_visible(!start_in_tray),
        // eframe 0.29 uses Glow here; keep the renderer explicit for the Windows startup path.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "Voice Mixer",
        options,
        Box::new(move |cc| {
            apply_style(&cc.egui_ctx);
            fonts::apply(&cc.egui_ctx, &runtime_cfg.interface_font);
            Ok(Box::new(App::new(
                &cc.egui_ctx,
                runtime_cfg,
                tx,
                shared,
                resume_running,
            )))
        }),
    )
}

// ───────────────────────────── Приложение ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Mixer,
    Mic,
    Voices,
    Pad,
    Binds,
    Settings,
    Recap,
    Donate,
    News,
    Support,
}

/// Что сейчас назначается: ждём нажатие сочетания клавиш.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Sound(usize),
    Bind(usize),
}

#[derive(Clone, PartialEq)]
enum Act {
    Sound(u64),
    Action(String),
}

/// Состояние, доступное потоку горячих клавиш (работает и когда окно скрыто в трее).
static LAST_BIND: Mutex<Option<(Act, Instant)>> = Mutex::new(None);

struct HotRt {
    cfg: Arc<Mutex<Config>>,
    tx: Mutex<Sender<Config>>,
    shared: Arc<Shared>,
    dirty: Arc<AtomicBool>,
}

impl HotRt {
    fn run(&self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Sound(id) => {
                let c = self.cfg.lock().unwrap();
                if let Some(i) = c.sounds.iter().position(|s| s.id == id) {
                    play_cfg_sound(&self.shared, &c, i);
                }
            }
            Act::Action(name) => {
                if let Some(id) = name
                    .strip_prefix("sound:")
                    .and_then(|id| id.parse::<u64>().ok())
                {
                    self.run(Act::Sound(id), ctx);
                    return;
                }
                if name == "stop_sounds" {
                    self.shared.pad.stop_all();
                    return;
                }
                if name == "show_window" {
                    show_window(ctx);
                    return;
                }
                let snapshot = {
                    let mut c = self.cfg.lock().unwrap();
                    // действия с микрофоном относятся к тому, который сейчас используется
                    let active = self.shared.info.lock().unwrap().active_mic_idx.unwrap_or(0);
                    let mic_idx = active.min(c.mics.len().saturating_sub(1));
                    match name.as_str() {
                        "toggle_mic_mute" => {
                            if let Some(m) = c.mics.get_mut(mic_idx) {
                                m.muted = !m.muted;
                            }
                        }
                        "toggle_denoise" => {
                            if let Some(m) = c.mics.get_mut(mic_idx) {
                                m.denoise_on = !m.denoise_on;
                            }
                        }
                        "toggle_gate" => {
                            if let Some(m) = c.mics.get_mut(mic_idx) {
                                m.gate_on = !m.gate_on;
                            }
                        }
                        "toggle_running" => c.running = !c.running,
                        "voice_toggle" => c.voice_enabled = !c.voice_enabled,
                        n if n.starts_with("voice:") => {
                            let id = n[6..].to_string();
                            if c.voices.iter().any(|v| v.id == id) {
                                c.voice_active = id;
                                c.voice_enabled = true;
                            } else {
                                return;
                            }
                        }
                        "toggle_monitor" => c.monitor_on = !c.monitor_on,
                        n if n.starts_with("app:") => {
                            let exe = n[4..].to_string();
                            match c.apps.iter_mut().find(|a| a.exe.eq_ignore_ascii_case(&exe)) {
                                Some(a) => a.enabled = !a.enabled,
                                None => return,
                            }
                        }
                        _ => return,
                    }
                    c.clone()
                };
                snapshot.save();
                let _ = self.tx.lock().unwrap().send(snapshot);
                self.dirty.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        }
    }
}

/// Периодическая проверка обновлений: через 12 секунд после запуска и затем раз в 6 часов.
fn start_update_thread(ctx: egui::Context, upd: Arc<update::Updater>, cfg: Arc<Mutex<Config>>) {
    if !cfg!(windows) {
        let _ = (ctx, upd, cfg);
        return;
    }
    std::thread::Builder::new()
        .name("updates".into())
        .spawn(move || {
            // При автозапуске WebView/рендерер Windows иногда ещё не готов.
            // Даём окну и аудиостеку стабилизироваться до сетевой проверки.
            std::thread::sleep(Duration::from_secs(18));
            loop {
                let (check, auto) = {
                    let c = cfg.lock().unwrap();
                    (c.update_check, c.update_mode == "auto")
                };
                if check {
                    upd.check_blocking(&ctx, auto);
                }
                std::thread::sleep(Duration::from_secs(6 * 3600));
            }
        })
        .ok();
}

fn start_hotkey_thread(ctx: egui::Context, map: Arc<Mutex<HashMap<u32, Act>>>, rt: Arc<HotRt>) {
    std::thread::Builder::new()
        .name("hotkeys".into())
        .spawn(move || {
            let rx = GlobalHotKeyEvent::receiver();
            while let Ok(ev) = rx.recv() {
                if ev.state != HotKeyState::Pressed {
                    continue;
                }
                let act = map.lock().unwrap().get(&ev.id).cloned();
                if let Some(a) = act {
                    *LAST_BIND.lock().unwrap() = Some((a.clone(), Instant::now()));
                    rt.run(a, &ctx);
                    ctx.request_repaint();
                }
            }
        })
        .ok();
}

/// Действия, на которые можно повесить бинд: (id, название).
fn bind_actions(cfg: &Config) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![
        (
            "toggle_mic_mute".into(),
            "Выключить / включить микрофон".into(),
        ),
        ("toggle_denoise".into(), "Шумоподавление вкл / выкл".into()),
        ("toggle_gate".into(), "Гейт по голосу вкл / выкл".into()),
        ("toggle_monitor".into(), "Прослушивание вкл / выкл".into()),
        (
            "toggle_running".into(),
            "Запустить / остановить микшер".into(),
        ),
        ("stop_sounds".into(), "Остановить все звуки Soundpad".into()),
        ("show_window".into(), "Показать окно".into()),
        ("voice_toggle".into(), "Смена голоса вкл / выкл".into()),
    ];
    for sound in &cfg.sounds {
        v.push((
            format!("sound:{}", sound.id),
            format!("Звук: {}", sound.name),
        ));
    }
    for vc in &cfg.voices {
        v.push((format!("voice:{}", vc.id), format!("Голос: {}", vc.name)));
    }
    for a in &cfg.apps {
        let name = if a.label.is_empty() {
            a.exe.clone()
        } else {
            a.label.clone()
        };
        v.push((
            format!("app:{}", a.exe),
            format!("Звук приложения вкл / выкл: {name}"),
        ));
    }
    v
}

fn action_label(cfg: &Config, id: &str) -> String {
    bind_actions(cfg)
        .into_iter()
        .find(|(i, _)| i == id)
        .map(|(_, l)| l)
        .unwrap_or_else(|| id.to_string())
}

fn signature(cfg: &Config) -> String {
    let mut s = String::new();
    for x in cfg.sounds.iter() {
        if !x.key.is_empty() {
            s.push_str(&format!("S{}={};", x.id, x.key));
        }
    }
    for x in &cfg.binds {
        if !x.key.is_empty() {
            s.push_str(&format!("B{}={};", x.action, x.key));
        }
    }
    s
}

/// Имя клавиши в формате, понятном global-hotkey. None — клавиша не поддерживается.
fn key_name(k: egui::Key) -> Option<String> {
    let d = format!("{:?}", k);
    match d.as_str() {
        "Space" | "Enter" | "Tab" | "Backspace" | "Insert" | "Delete" | "Home" | "End"
        | "PageUp" | "PageDown" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" => {
            Some(d.clone())
        }
        _ if d.len() == 1 && d.chars().all(|c| c.is_ascii_uppercase()) => Some(d.clone()),
        _ if d.starts_with("Num") && d.len() == 4 => Some(d[3..].to_string()),
        _ if d.len() > 1 && d.starts_with('F') && d[1..].chars().all(|c| c.is_ascii_digit()) => {
            Some(d.clone())
        }
        _ => None,
    }
}

fn is_fkey(name: &str) -> bool {
    name.len() > 1 && name.starts_with('F') && name[1..].chars().all(|c| c.is_ascii_digit())
}

fn custom_titlebar_enabled(native_frame: bool) -> bool {
    !native_frame
}

#[derive(Clone, Copy)]
enum TitlebarIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn titlebar_control(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    label: &'static str,
    icon: TitlebarIcon,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let highlighted = response.hovered() || response.has_focus();
    let hover =
        ui.ctx()
            .animate_bool_with_time(response.id, highlighted, ui.style().animation_time);
    let close = matches!(icon, TitlebarIcon::Close);
    let close_color = Color32::from_rgb(188, 55, 64);
    let background = if close {
        donate::mix(pal().card, close_color, hover * 0.8)
    } else {
        donate::mix(pal().card, pal().accent, hover * 0.28)
    };
    let outline = if close {
        donate::mix(pal().accent_light, Color32::WHITE, hover)
    } else {
        donate::mix(pal().accent, pal().accent_light, hover)
    };
    let color = donate::mix(pal().dim, Color32::WHITE, hover);
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(5.0), background);
    painter.rect_stroke(
        rect.shrink(0.5),
        Rounding::same(5.0),
        Stroke::new(1.2 + hover * 0.6, outline),
    );

    let center = rect.center();
    let stroke = Stroke::new(1.6_f32, color);
    match icon {
        TitlebarIcon::Minimize => {
            painter.line_segment([center + vec2(-5.0, 3.0), center + vec2(5.0, 3.0)], stroke);
        }
        TitlebarIcon::Maximize => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, vec2(10.0, 10.0)),
                Rounding::ZERO,
                stroke,
            );
        }
        TitlebarIcon::Restore => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center + vec2(-1.5, 1.0), vec2(9.0, 9.0)),
                Rounding::ZERO,
                stroke,
            );
            painter.rect_stroke(
                egui::Rect::from_center_size(center + vec2(1.5, -1.0), vec2(9.0, 9.0)),
                Rounding::ZERO,
                stroke,
            );
        }
        TitlebarIcon::Close => {
            painter.line_segment([center + vec2(-4.5, -4.5), center + vec2(4.5, 4.5)], stroke);
            painter.line_segment([center + vec2(4.5, -4.5), center + vec2(-4.5, 4.5)], stroke);
        }
    }

    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

fn window_resize_edges(ctx: &egui::Context) {
    if ctx.input(|input| input.viewport().maximized.unwrap_or(false)) {
        return;
    }

    let screen = ctx.screen_rect();
    let edge = 8.0;
    let corner = 18.0;
    let zones = [
        (
            "north",
            egui::viewport::ResizeDirection::North,
            egui::CursorIcon::ResizeVertical,
            egui::Rect::from_min_max(
                egui::pos2(screen.left() + corner, screen.top()),
                egui::pos2(screen.right() - corner, screen.top() + edge),
            ),
        ),
        (
            "south",
            egui::viewport::ResizeDirection::South,
            egui::CursorIcon::ResizeVertical,
            egui::Rect::from_min_max(
                egui::pos2(screen.left() + corner, screen.bottom() - edge),
                egui::pos2(screen.right() - corner, screen.bottom()),
            ),
        ),
        (
            "east",
            egui::viewport::ResizeDirection::East,
            egui::CursorIcon::ResizeHorizontal,
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - edge, screen.top() + corner),
                egui::pos2(screen.right(), screen.bottom() - corner),
            ),
        ),
        (
            "west",
            egui::viewport::ResizeDirection::West,
            egui::CursorIcon::ResizeHorizontal,
            egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.top() + corner),
                egui::pos2(screen.left() + edge, screen.bottom() - corner),
            ),
        ),
        (
            "north_east",
            egui::viewport::ResizeDirection::NorthEast,
            egui::CursorIcon::ResizeNeSw,
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - corner, screen.top()),
                egui::pos2(screen.right(), screen.top() + corner),
            ),
        ),
        (
            "north_west",
            egui::viewport::ResizeDirection::NorthWest,
            egui::CursorIcon::ResizeNwSe,
            egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.top()),
                egui::pos2(screen.left() + corner, screen.top() + corner),
            ),
        ),
        (
            "south_east",
            egui::viewport::ResizeDirection::SouthEast,
            egui::CursorIcon::ResizeNwSe,
            egui::Rect::from_min_max(
                egui::pos2(screen.right() - corner, screen.bottom() - corner),
                egui::pos2(screen.right(), screen.bottom()),
            ),
        ),
        (
            "south_west",
            egui::viewport::ResizeDirection::SouthWest,
            egui::CursorIcon::ResizeNeSw,
            egui::Rect::from_min_max(
                egui::pos2(screen.left(), screen.bottom() - corner),
                egui::pos2(screen.left() + corner, screen.bottom()),
            ),
        ),
    ];
    for (id, direction, cursor, rect) in zones {
        egui::Area::new(egui::Id::new(("window_resize_edge", id)))
            .fixed_pos(rect.min)
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ctx, |ui| {
                let (hit_rect, response) = ui.allocate_exact_size(rect.size(), Sense::drag());
                let hover = ctx.animate_bool_with_time(
                    response.id,
                    response.hovered(),
                    ctx.style().animation_time,
                );
                if hover > 0.0 {
                    let accent = pal().accent;
                    let light = pal().accent_light;
                    ui.painter().rect_filled(
                        hit_rect,
                        Rounding::ZERO,
                        Color32::from_rgba_unmultiplied(
                            accent.r(),
                            accent.g(),
                            accent.b(),
                            (42.0 * hover) as u8,
                        ),
                    );
                    ui.painter().rect_stroke(
                        hit_rect.shrink(0.5),
                        Rounding::ZERO,
                        Stroke::new(
                            1.5_f32,
                            Color32::from_rgba_unmultiplied(
                                light.r(),
                                light.g(),
                                light.b(),
                                (210.0 * hover) as u8,
                            ),
                        ),
                    );
                }
                let response = response
                    .on_hover_cursor(cursor)
                    .on_hover_text("Изменить размер окна");
                if response.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                }
            });
    }
}

fn open_local_folder(path: &std::path::Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "linux")]
    let result = std::process::Command::new("xdg-open").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(path).spawn();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let result: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Открытие папки не поддерживается на этой платформе",
    ));
    let _ = result;
}

fn recap_tab_visible(moment: seasonal_time::LocalMoment) -> bool {
    seasonal_time::recap_year(moment).is_some()
}

fn collection_message(started: &str) -> String {
    format!(
        "Статистика собирается с {started} и хранится на этом устройстве. Звуковые данные и содержимое файлов не сохраняются."
    )
}

fn navigation_items() -> [(Tab, &'static str); 7] {
    [
        (Tab::Mixer, "Микшер"),
        (Tab::Mic, "Микрофон"),
        (Tab::Voices, "Голоса"),
        (Tab::Pad, "Soundpad"),
        (Tab::Binds, "Бинды"),
        (Tab::Settings, "Настройки"),
        (Tab::Support, "Обращения"),
    ]
}

fn tab_title(tab: Tab) -> &'static str {
    match tab {
        Tab::Mixer => "Микшер",
        Tab::Mic => "Микрофон",
        Tab::Voices => "Голоса",
        Tab::Pad => "Soundpad",
        Tab::Binds => "Бинды",
        Tab::Settings => "Настройки",
        Tab::Recap => "Итоги года",
        Tab::Donate => "Поддержать",
        Tab::News => "Новости",
        Tab::Support => "Обращения",
    }
}

fn nav_button(
    ui: &mut egui::Ui,
    tab: Tab,
    label: &str,
    active: bool,
    width: f32,
    height: f32,
) -> egui::Response {
    let text_color = if active { Color32::WHITE } else { pal().dim };
    let response = ui.add_sized(
        [width, height],
        egui::Button::new(
            RichText::new(format!("    {label}"))
                .size(15.0)
                .strong()
                .color(text_color),
        )
        .selected(active)
        .rounding(8.0),
    );
    let center = response.rect.left_center() + vec2(20.0, 0.0);
    if tab == Tab::Donate {
        donate::heart(ui.painter(), center, 6.0, text_color);
    } else {
        nav_icon(ui.painter(), center, tab, text_color);
    }
    response
}

/// Заметная кнопка «Поддержать» справа от вкладок: градиент, пульсирующее свечение и сердечко.
fn donate_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
    let t = ui.input(|i| i.time) as f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(150.0, 34.0), Sense::click());
    let pulse = 0.5 + 0.5 * (t * 2.2).sin();
    let p = pal();
    let hot = resp.hovered() || active;
    let (a, b) = if hot {
        (p.accent_light, p.accent)
    } else {
        (p.accent, p.accent.linear_multiply(0.72))
    };
    let painter = ui.painter();
    painter.rect_stroke(
        rect.expand(1.0 + 2.5 * pulse),
        11.0,
        Stroke::new(
            1.5_f32,
            p.accent_light
                .linear_multiply((0.35 + 0.55 * pulse).clamp(0.0, 1.0)),
        ),
    );
    donate::gradient_rounded(painter, rect, 9.0, a, b);
    donate::heart(
        painter,
        rect.left_center() + vec2(19.0, 0.0),
        6.5 + pulse,
        Color32::WHITE,
    );
    painter.text(
        rect.left_center() + vec2(34.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "Поддержать",
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Поддержать проект")
}

/// Значение фильтра «Без группы» (служебная строка, не совпадает с названием группы).
const NO_GROUP: &str = "\u{1}no-group";

/// Выбор режима воспроизведения звука.
fn mode_combo(ui: &mut egui::Ui, id: impl std::hash::Hash, v: &mut Option<bool>) {
    let label = match *v {
        None => "как в настройках",
        Some(true) => "останавливает другие",
        Some(false) => "играет поверх",
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(label)
        .show_ui(ui, |ui| {
            ui.selectable_value(v, None, "как в настройках");
            ui.selectable_value(v, Some(true), "останавливает другие");
            ui.selectable_value(v, Some(false), "играет поверх");
        });
}

/// Проиграть звук `i` из конфига с учётом режима (общего или своего).
fn play_cfg_sound(shared: &Shared, cfg: &Config, i: usize) {
    if let Some(s) = cfg.sounds.get(i) {
        let (exclusive, layer) = match s.exclusive {
            Some(true) => (true, false),
            Some(false) => (false, true),
            None => (cfg.pad_exclusive, false),
        };
        shared.pad.play(
            &s.path,
            s.id,
            s.name.clone(),
            s.volume,
            s.looped,
            exclusive,
            layer,
        );
    }
}

fn add_sound(cfg: &mut Config, path: &str) -> bool {
    let p = std::path::Path::new(path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if !soundpad::EXTENSIONS.contains(&ext.as_str()) || cfg.sounds.iter().any(|s| s.path == path) {
        return false;
    }
    let name = p
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("звук")
        .to_string();
    let volume = cfg.pad_default_volume;
    let id = cfg.sounds.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    cfg.sounds.push(SoundCfg {
        id,
        name,
        path: path.to_string(),
        volume,
        ..Default::default()
    });
    true
}

struct App {
    cfg: Config,
    tx: Sender<Config>,
    shared: Arc<Shared>,
    new_app: String,
    autostart: bool,
    autostart_error: Option<String>,
    tray: Option<TrayIcon>,
    tab: Tab,
    // горячие клавиши
    shared_cfg: Arc<Mutex<Config>>,
    dirty: Arc<AtomicBool>,
    hk: Option<GlobalHotKeyManager>,
    hk_map: Arc<Mutex<HashMap<u32, Act>>>,
    hk_regs: Vec<HotKey>,
    hk_sig: String,
    hk_dirty: bool,
    hk_paused: bool,
    cfg_prev: Config,
    was_visible: bool,
    repaint_until: Option<Instant>,
    window_outer_rect: Option<egui::Rect>,
    window_motion: Option<WindowMotion>,
    next_tray_retry: Instant,
    donate: donate::Data,
    hk_msgs: Vec<String>,
    capture: Option<Target>,
    capture_msg: String,
    preloaded_rate: u32,
    save_at: Option<Instant>,
    mic_sel: usize,
    mixer_app: usize,
    support_animation: Option<donate::SupportAnimation>,
    tex_loaded: bool,
    tex_donate_qr: Option<egui::TextureHandle>,
    tex_platforms: Vec<Option<egui::TextureHandle>>,
    upd: Arc<update::Updater>,
    upd_dismissed: String,
    upd_msg: String,
    pad_playing: HashMap<String, f32>,
    // Soundpad: поиск, фильтры, страницы
    pad_search: String,
    pad_group: String,
    pad_page: usize,
    pad_sort: bool,
    pad_filter_sig: String,
    pad_remove: Option<usize>,
    // профили и конфиги
    profile_name: String,
    profiles: Vec<String>,
    io_msg: String,
    season_clock: Arc<seasonal_time::SeasonClock>,
    effective_theme: String,
    stats: Option<Arc<year_stats::StatsRecorder>>,
    star_check: github_star::StarChecker,
    notifications: notifications::Center,
    telemetry: telemetry::Reporter,
    telemetry_tick_at: Instant,
    telemetry_mixer_seconds: f64,
    telemetry_stats_year: i32,
    telemetry_stats_sounds: u64,
    telemetry_stats_voice_seconds: u64,
    telemetry_stats_voice_activations: u64,
    reported_error_codes: HashSet<&'static str>,
    auth: auth::AuthManager,
    support_center: support::SupportCenter,
    resume_running: bool,
    authenticated: bool,
    ai_voice_tab: bool,
    ai_models: Vec<ai_models::ScannedModel>,
    ai_scan_rx: Option<Receiver<Vec<ai_models::ScannedModel>>>,
    ai_install_rx: Option<Receiver<Result<ai_models::ModelManifest, String>>>,
    ai_pending_installs: VecDeque<ai_models::InstallJob>,
    ai_install_progress: ai_models::SharedProgress,
    ai_catalog: Vec<ai_models::CatalogModel>,
    ai_catalog_rx: Option<Receiver<Result<Vec<ai_models::CatalogModel>, String>>>,
    ai_catalog_started: bool,
    ai_catalog_error: String,
    ai_scan_started: bool,
    ai_selected_model: Option<String>,
    ai_selected_preset: Option<String>,
    ai_message: String,
}

#[derive(Clone, Copy)]
struct WindowMotion {
    started: Instant,
    direction: egui::Vec2,
}

impl App {
    /// Записать конфиг на диск, если есть несохранённые изменения.
    fn flush_cfg(&mut self) {
        if self.save_at.take().is_some() {
            self.cfg.save();
        }
    }

    fn record_tab_usage(&mut self, tab: Tab) {
        let feature = match tab {
            Tab::Mixer => "mixer",
            Tab::Mic => "microphone",
            Tab::Voices => "voice_effects",
            Tab::Pad => "soundpad",
            Tab::Binds => "hotkeys",
            Tab::Settings => "profiles",
            Tab::Recap => "mixer",
            Tab::Donate => "donations",
            Tab::News => "notifications",
            Tab::Support => "notifications",
        };
        self.telemetry.record_feature(feature);
    }

    fn observe_error(&mut self, code: &'static str, active: bool) {
        if active {
            if self.reported_error_codes.insert(code) {
                self.telemetry.record_error(code);
            }
        } else {
            self.reported_error_codes.remove(code);
        }
    }

    fn track_telemetry_counters(&mut self) {
        let now = Instant::now();
        let elapsed = now
            .checked_duration_since(self.telemetry_tick_at)
            .unwrap_or_default()
            .min(Duration::from_secs(5));
        self.telemetry_tick_at = now;
        if self.cfg.running {
            self.telemetry_mixer_seconds += elapsed.as_secs_f64();
            let whole_seconds = self.telemetry_mixer_seconds.floor() as u64;
            if whole_seconds > 0 {
                self.telemetry_mixer_seconds -= whole_seconds as f64;
                self.telemetry
                    .record_counter("mixer_seconds", whole_seconds);
            }
        }

        let Some(stats) = self.stats.as_ref() else {
            return;
        };
        let year = chrono::Local::now().year();
        let usage = stats.snapshot(year);
        if year != self.telemetry_stats_year {
            self.telemetry_stats_year = year;
            self.telemetry_stats_sounds = usage.sound_playbacks;
            self.telemetry_stats_voice_seconds = usage
                .voices
                .iter()
                .map(|voice| voice.processed_seconds)
                .sum();
            self.telemetry_stats_voice_activations =
                usage.voices.iter().map(|voice| voice.activations).sum();
            return;
        }

        let sounds = usage.sound_playbacks;
        let voice_seconds: u64 = usage
            .voices
            .iter()
            .map(|voice| voice.processed_seconds)
            .sum();
        let voice_activations: u64 = usage.voices.iter().map(|voice| voice.activations).sum();
        self.telemetry.record_counter(
            "sounds_played",
            sounds.saturating_sub(self.telemetry_stats_sounds),
        );
        self.telemetry.record_counter(
            "voice_seconds",
            voice_seconds.saturating_sub(self.telemetry_stats_voice_seconds),
        );
        self.telemetry.record_counter(
            "voice_activations",
            voice_activations.saturating_sub(self.telemetry_stats_voice_activations),
        );
        self.telemetry_stats_sounds = sounds;
        self.telemetry_stats_voice_seconds = voice_seconds;
        self.telemetry_stats_voice_activations = voice_activations;
    }

    fn ui_auth_gate(&mut self, ctx: &egui::Context) {
        VISIBLE.store(true, Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal().bg))
            .show(ctx, |ui| {
                if self.new_year_visuals_active() {
                    winter_ui::paint_background_snow(
                        ui.painter(),
                        ui.max_rect(),
                        ui.input(|input| input.time) as f32,
                        0.7,
                    );
                }
                if custom_titlebar_enabled(self.cfg.native_window_frame) {
                    self.ui_window_titlebar(ui);
                }
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.24).max(36.0));
                    egui::Frame::none()
                        .fill(pal().card)
                        .stroke(Stroke::new(1.0_f32, pal().border))
                        .rounding(16.0)
                        .inner_margin(egui::Margin::same(28.0))
                        .show(ui, |ui| {
                            ui.set_max_width(480.0);
                            ui.label(RichText::new("Учётная запись Voice Mixer").size(25.0).strong());
                            ui.add_space(8.0);
                            ui.label(RichText::new("Войдите через GitHub, чтобы продолжить. Аккаунт позволяет хранить настройки проекта и защищает функции сообщества от спама.").color(pal().dim));
                            ui.add_space(18.0);
                            match self.auth.state() {
                                auth::State::Checking | auth::State::RequestingCode | auth::State::Verifying => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(match self.auth.state() {
                                            auth::State::Checking => "Проверяем сохранённый вход…",
                                            auth::State::Verifying => "Проверяем аккаунт GitHub…",
                                            _ => "Запрашиваем код для входа…",
                                        });
                                    });
                                }
                                auth::State::AwaitingAuthorization { user_code, verification_uri } => {
                                    ui.label("Откройте GitHub и введите этот код:");
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(user_code).size(27.0).strong().color(pal().accent_light));
                                    ui.hyperlink_to("Открыть страницу подтверждения GitHub", verification_uri);
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| { ui.spinner(); ui.label("Ожидаем подтверждение…"); });
                                }
                                auth::State::Error(message) => {
                                    ui.colored_label(YELLOW, message);
                                    ui.add_space(10.0);
                                    if ui.button("Повторить вход через GitHub").clicked() {
                                        self.auth.begin_login();
                                    }
                                }
                                auth::State::SignedOut => {
                                    if ui.button(RichText::new("Создать аккаунт / войти через GitHub").strong()).clicked() {
                                        self.auth.begin_login();
                                    }
                                }
                                auth::State::SignedIn { .. } => {}
                            }
                            ui.add_space(12.0);
                            ui.label(RichText::new("Подробности об аккаунтах и данных опубликованы в репозитории.").small().color(pal().dim));
                            ui.hyperlink_to("Политика данных", "https://github.com/Waywardfucker/voice_mixer/blob/main/PRIVACY.md");
                        });
                });
            });
    }

    fn track_window_motion(&mut self, ctx: &egui::Context) {
        let current = ctx.input(|input| input.viewport().outer_rect);
        let Some(current) = current else {
            return;
        };

        if let Some(previous) = self.window_outer_rect {
            let direction = current.min - previous.min;
            let resized = (current.size() - previous.size()).length_sq() > 9.0;
            if direction.length_sq() > 1.0 && !resized {
                self.window_motion = Some(WindowMotion {
                    started: Instant::now(),
                    direction,
                });
            }
        }
        self.window_outer_rect = Some(current);
    }

    fn paint_window_motion(&mut self, ctx: &egui::Context) {
        let Some(motion) = self.window_motion else {
            return;
        };
        let duration = Duration::from_millis(240);
        let progress = motion.started.elapsed().as_secs_f32() / duration.as_secs_f32();
        if progress >= 1.0 {
            self.window_motion = None;
            return;
        }

        ctx.request_repaint_after(Duration::from_millis(16));
        let screen = ctx.screen_rect();
        let eased = progress * progress * (3.0 - 2.0 * progress);
        let fade = (1.0 - progress).powi(2);
        let length = 84.0;
        let (center, size) = if motion.direction.x.abs() >= motion.direction.y.abs() {
            let direction = motion.direction.x.signum();
            let travel = (screen.width() - length).max(0.0);
            let start = if direction > 0.0 {
                screen.left() + length * 0.5
            } else {
                screen.right() - length * 0.5
            };
            (
                egui::pos2(start + direction * travel * eased, screen.top() + 2.0),
                vec2(length, 3.0),
            )
        } else {
            let direction = motion.direction.y.signum();
            let travel = (screen.height() - length).max(0.0);
            let start = if direction > 0.0 {
                screen.top() + length * 0.5
            } else {
                screen.bottom() - length * 0.5
            };
            (
                egui::pos2(screen.right() - 2.0, start + direction * travel * eased),
                vec2(3.0, length),
            )
        };
        let rect = egui::Rect::from_center_size(center, size);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("window_motion_glint"),
        ));
        painter.rect_filled(
            rect.expand(2.0),
            3.0,
            pal().accent.gamma_multiply(0.12 * fade),
        );
        painter.rect_filled(rect, 1.5, pal().accent_light.gamma_multiply(0.85 * fade));
    }

    fn new(
        ctx: &egui::Context,
        cfg: Config,
        tx: Sender<Config>,
        shared: Arc<Shared>,
        resume_running: bool,
    ) -> Self {
        ctx.add_bytes_loader(Arc::new(net::HttpBytesLoader::default()));
        let mut app = Self::new_ui(cfg, tx, shared);
        app.auth = auth::AuthManager::new();
        app.resume_running = resume_running;
        let _ = SHARED_CFG.set(app.shared_cfg.clone());
        let rt = Arc::new(HotRt {
            cfg: app.shared_cfg.clone(),
            tx: Mutex::new(app.tx.clone()),
            shared: app.shared.clone(),
            dirty: app.dirty.clone(),
        });
        start_hotkey_thread(ctx.clone(), app.hk_map.clone(), rt);
        start_show_listener(ctx.clone());
        start_update_thread(ctx.clone(), app.upd.clone(), app.shared_cfg.clone());
        if let Err(error) = migrate_autostart() {
            app.autostart_error = Some(error.to_string());
        }
        app.autostart = autostart_enabled().unwrap_or_else(|error| {
            app.autostart_error = Some(error.to_string());
            false
        });
        app.tray = make_tray(ctx);
        app.hk = GlobalHotKeyManager::new().ok();
        app.profiles = Config::list_profiles();
        app.sync_hotkeys(false);
        app.hk_sig = signature(&app.cfg);
        app
    }

    fn new_ui(cfg: Config, tx: Sender<Config>, shared: Arc<Shared>) -> Self {
        let cfg_prev = cfg.clone();
        let notification_read_ids = cfg.notification_read_ids.clone();
        let telemetry_last_day = cfg.telemetry_last_day.clone();
        let shared_cfg = Arc::new(Mutex::new(cfg.clone()));
        let stats = shared.stats.clone();
        let telemetry_stats_year = chrono::Local::now().year();
        let telemetry_usage = stats
            .as_ref()
            .map(|recorder| recorder.snapshot(telemetry_stats_year))
            .unwrap_or_default();
        let telemetry_stats_voice_seconds = telemetry_usage
            .voices
            .iter()
            .map(|voice| voice.processed_seconds)
            .sum();
        let telemetry_stats_voice_activations = telemetry_usage
            .voices
            .iter()
            .map(|voice| voice.activations)
            .sum();
        let season_clock = shared.season_clock.clone();
        let effective_theme = effective_theme_name(&cfg.theme, season_clock.current_moment());
        Self {
            cfg,
            tx,
            shared,
            new_app: String::new(),
            autostart: false,
            autostart_error: None,
            tray: None,
            tab: Tab::Mixer,
            shared_cfg,
            dirty: Arc::new(AtomicBool::new(false)),
            hk: None,
            hk_map: Arc::new(Mutex::new(HashMap::new())),
            hk_regs: Vec::new(),
            hk_sig: String::from("~init"),
            hk_dirty: false,
            hk_paused: false,
            cfg_prev,
            was_visible: false,
            repaint_until: None,
            window_outer_rect: None,
            window_motion: None,
            next_tray_retry: Instant::now() + Duration::from_secs(2),
            donate: donate::Data::new(),
            hk_msgs: Vec::new(),
            capture: None,
            capture_msg: String::new(),
            preloaded_rate: 0,
            save_at: None,
            mic_sel: 0,
            mixer_app: 0,
            support_animation: None,
            tex_loaded: false,
            tex_donate_qr: None,
            tex_platforms: Vec::new(),
            upd: update::Updater::new(),
            upd_dismissed: String::new(),
            upd_msg: String::new(),
            pad_playing: HashMap::new(),
            pad_search: String::new(),
            pad_group: String::new(),
            pad_page: 0,
            pad_sort: false,
            pad_filter_sig: String::new(),
            pad_remove: None,
            profile_name: String::new(),
            profiles: Vec::new(),
            io_msg: String::new(),
            season_clock,
            effective_theme,
            stats,
            star_check: github_star::StarChecker::new(),
            notifications: notifications::Center::new(&notification_read_ids),
            telemetry: telemetry::Reporter::new(&telemetry_last_day),
            telemetry_tick_at: Instant::now(),
            telemetry_mixer_seconds: 0.0,
            telemetry_stats_year,
            telemetry_stats_sounds: telemetry_usage.sound_playbacks,
            telemetry_stats_voice_seconds,
            telemetry_stats_voice_activations,
            reported_error_codes: HashSet::new(),
            auth: auth::AuthManager::empty_for_tests(),
            support_center: support::SupportCenter::default(),
            resume_running: false,
            authenticated: false,
            ai_voice_tab: false,
            ai_models: Vec::new(),
            ai_scan_rx: None,
            ai_install_rx: None,
            ai_pending_installs: VecDeque::new(),
            ai_install_progress: ai_models::SharedProgress::default(),
            ai_catalog: Vec::new(),
            ai_catalog_rx: None,
            ai_catalog_started: false,
            ai_catalog_error: String::new(),
            ai_scan_started: false,
            ai_selected_model: None,
            ai_selected_preset: None,
            ai_message: String::new(),
        }
    }

    fn start_ai_model_scan(&mut self) {
        if self.ai_scan_rx.is_some() {
            return;
        }
        let root = self.cfg.ai_models_path();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(&root);
            let scanned = ai_models::scan_installed(&root);
            let _ = tx.send(scanned);
        });
        self.ai_scan_rx = Some(rx);
        self.ai_scan_started = true;
    }

    fn poll_ai_model_scan(&mut self, ctx: &egui::Context) {
        let install_result =
            self.ai_install_rx
                .as_ref()
                .and_then(|receiver| match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(150));
                        None
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Some(Err("Установка завершилась с ошибкой".into()))
                    }
                });
        if let Some(result) = install_result {
            self.ai_install_rx = None;
            self.ai_message = match result {
                Ok(model) => {
                    self.telemetry.record_counter("ai_models_installed", 1);
                    self.activate_ai_model(&model);
                    format!("Модель «{}» установлена и включена для ИИ-голоса", model.name)
                }
                Err(error) => error,
            };
            self.ai_scan_started = false;
            self.start_ai_model_scan();
        }
        let Some(receiver) = self.ai_scan_rx.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Ok(models) => {
                self.ai_models = models;
                if self.ai_models.iter().any(|model| {
                    model
                        .manifest
                        .as_ref()
                        .is_some_and(|m| m.id == self.cfg.ai_voice_model)
                }) {
                    self.ai_selected_model = Some(self.cfg.ai_voice_model.clone());
                } else if self.ai_voice_tab {
                    self.cfg.ai_voice_enabled = false;
                }
                self.ai_scan_rx = None;
                if self.ai_message.is_empty() {
                    self.ai_message = "Проверка моделей завершена".into();
                }
                self.advance_ai_install_queue();
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150))
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ai_scan_rx = None;
                self.ai_message = "Проверка моделей завершилась с ошибкой".into();
                self.advance_ai_install_queue();
            }
        }
    }

    fn activate_ai_model(&mut self, model: &ai_models::ModelManifest) {
        self.ai_selected_model = Some(model.id.clone());
        self.cfg.ai_voice_model = model.id.clone();
        let preset_id = self
            .cfg
            .ai_model_presets
            .iter()
            .find(|preset| preset.model_id == model.id)
            .map(|preset| preset.id.clone())
            .unwrap_or_else(|| format!("ai-{}-1", model.id));
        if !self
            .cfg
            .ai_model_presets
            .iter()
            .any(|preset| preset.id == preset_id)
        {
            let recommended = self
                .ai_catalog
                .iter()
                .find(|item| item.id == model.id)
                .map(|item| item.recommended.clone())
                .unwrap_or_default();
            self.cfg.ai_model_presets.push(ai_models::ModelPreset {
                id: preset_id.clone(),
                model_id: model.id.clone(),
                name: "По умолчанию".into(),
                settings: ai_models::ModelSettings {
                    pitch_shift: recommended.pitch_shift.clamp(-12.0, 12.0),
                    rms_mix_rate: recommended.rms_mix_rate.clamp(0.0, 1.0),
                    index_strength: recommended.index_rate.clamp(0.0, 1.0),
                    ..Default::default()
                },
            });
        }
        self.ai_selected_preset = Some(preset_id.clone());
        self.cfg.ai_voice_preset = preset_id;
        self.cfg.ai_voice_enabled = true;
    }

    fn activate_ai_model_by_id(&mut self, id: &str) {
        if let Some(model) = self.ai_models.iter().find_map(|model| {
            model
                .manifest
                .as_ref()
                .filter(|manifest| manifest.id == id)
                .cloned()
        }) {
            self.activate_ai_model(&model);
        }
    }

    fn start_ai_model_install(&mut self, source: std::path::PathBuf) {
        self.queue_ai_install(ai_models::InstallJob::Directory(source));
    }

    fn start_ai_catalog_install(&mut self, model: ai_models::CatalogModel) {
        self.queue_ai_install(ai_models::InstallJob::Catalog(model));
    }

    fn start_ai_raw_folder_convert(&mut self, folder: std::path::PathBuf) {
        self.queue_ai_install(ai_models::InstallJob::RawFolder(folder));
    }

    fn queue_ai_install(&mut self, job: ai_models::InstallJob) {
        if self
            .ai_pending_installs
            .iter()
            .any(|pending| pending == &job)
        {
            return;
        }
        self.ai_pending_installs.push_back(job);
        self.ai_message = if self.ai_pending_installs.len() == 1 {
            "Готовим установку в фоне…".into()
        } else {
            format!("В очереди на установку: {}", self.ai_pending_installs.len())
        };
        self.advance_ai_install_queue();
    }

    fn start_ai_catalog_fetch(&mut self) {
        if self.ai_catalog_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(ai_models::fetch_verified_catalog());
        });
        self.ai_catalog_rx = Some(rx);
        self.ai_catalog_started = true;
        self.ai_catalog_error.clear();
    }

    fn poll_ai_catalog(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.ai_catalog_rx.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Ok(Ok(models)) => {
                self.ai_catalog = models;
                self.ai_catalog_rx = None;
                self.ai_catalog_error.clear();
                ctx.request_repaint();
            }
            Ok(Err(error)) => {
                self.ai_catalog_rx = None;
                self.ai_catalog_error = error;
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ai_catalog_rx = None;
                self.ai_catalog_error = "Загрузка каталога завершилась с ошибкой".into();
            }
        }
    }

    fn advance_ai_install_queue(&mut self) {
        if self.ai_install_rx.is_some() || self.ai_scan_rx.is_some() {
            return;
        }
        let Some(job) = self.ai_pending_installs.pop_front() else {
            return;
        };
        let root = self.cfg.ai_models_path();
        let progress = self.ai_install_progress.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = match job {
                ai_models::InstallJob::Directory(source) => {
                    install_directory_job(&source, &root, &progress)
                }
                #[cfg(any(target_os = "linux", windows))]
                ai_models::InstallJob::Catalog(model) => {
                    ai_install::install_catalog_model(&model, &root, &progress)
                }
                #[cfg(any(target_os = "linux", windows))]
                ai_models::InstallJob::RawFolder(folder) => {
                    ai_install::install_raw_rvc_folder(&folder, &root, &progress)
                }
                #[cfg(not(any(target_os = "linux", windows)))]
                ai_models::InstallJob::Catalog(_) | ai_models::InstallJob::RawFolder(_) => {
                    Err("Автоматическая установка и преобразование RVC доступны на Windows и Linux"
                        .into())
                }
            };
            let _ = tx.send(result);
        });
        self.ai_install_rx = Some(rx);
        self.ai_message = if self.ai_pending_installs.is_empty() {
            "Готовим установку в фоне…".into()
        } else {
            format!(
                "Устанавливаем пакет. В очереди ещё: {}",
                self.ai_pending_installs.len()
            )
        };
    }

    fn ui_ai_models(&mut self, ui: &mut egui::Ui) {
        if !self.ai_scan_started {
            self.start_ai_model_scan();
        }
        if !self.ai_catalog_started {
            self.start_ai_catalog_fetch();
        }
        let ai_busy = self.ai_scan_rx.is_some()
            || self.ai_install_rx.is_some()
            || !self.ai_pending_installs.is_empty();
        card(ui, "Локальные ИИ-модели", |ui| {
            ui.label(RichText::new("ИИ-обработка RVC выполняется локально. Используется Vulkan, а если он недоступен — CPU. Задержка будет заметной и зависит от видеокарты, процессора и модели.").color(pal().dim));
            ui.label(RichText::new("Модель и микрофонный звук остаются на этом компьютере. Перед установкой проверяются состав пакета, размер и SHA-256 файлов. Скрипты установки не запускаются.").small().color(pal().dim));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Папка моделей").strong());
                ui.monospace(self.cfg.ai_models_path().display().to_string());
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!ai_busy, egui::Button::new("Изменить папку…"))
                    .on_hover_text(
                        "Выберите папку, где Voice Mixer будет хранить и искать ИИ-модели",
                    )
                    .clicked()
                {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Выберите папку для ИИ-моделей")
                        .pick_folder()
                    {
                        self.cfg.ai_models_dir = folder.to_string_lossy().into_owned();
                        self.ai_models.clear();
                        self.ai_selected_model = None;
                        self.ai_scan_started = false;
                        self.ai_message = "Папка моделей изменена — проверяем содержимое".into();
                        self.start_ai_model_scan();
                    }
                }
                if ui
                    .add_enabled(
                        !ai_busy && !self.cfg.ai_models_dir.is_empty(),
                        egui::Button::new("Сбросить путь"),
                    )
                    .clicked()
                {
                    self.cfg.ai_models_dir.clear();
                    self.ai_models.clear();
                    self.ai_selected_model = None;
                    self.ai_scan_started = false;
                    self.ai_message = "Возвращена стандартная папка моделей".into();
                    self.start_ai_model_scan();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Каталог моделей на GitHub").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(
                        "https://github.com/Waywardfucker/voice_mixer/tree/main/models",
                    ));
                }
                if ui.button("Открыть папку моделей").clicked() {
                    let path = self.cfg.ai_models_path();
                    let _ = std::fs::create_dir_all(&path);
                    open_local_folder(&path);
                }
                if ui
                    .add_enabled(!ai_busy, egui::Button::new("Выбрать папку модели…"))
                    .clicked()
                {
                    if let Some(source) = rfd::FileDialog::new()
                        .set_title("Выберите папку с RVC-моделью (.pth) или готовым пакетом")
                        .pick_folder()
                    {
                        self.start_ai_model_install(source);
                    }
                }
                if ui
                    .add_enabled(!ai_busy, egui::Button::new("Проверить модели"))
                    .clicked()
                {
                    self.ai_models.clear();
                    self.ai_scan_started = false;
                    self.ai_message.clear();
                    self.start_ai_model_scan();
                }
            });
            #[cfg(any(target_os = "linux", windows))]
            {
                let supported = self.ai_models.iter().any(|model| {
                    model.manifest.as_ref().is_some_and(|manifest| {
                        manifest.id == self.cfg.ai_voice_model
                            && manifest.engine == ai_models::ENGINE_MAOLAN_RVC
                    })
                });
                ui.add_enabled(
                    supported,
                    egui::Checkbox::new(
                        &mut self.cfg.ai_voice_enabled,
                        "Включить ИИ-преобразование",
                    ),
                );
                ui.label(
                    RichText::new(self.shared.mic.ai_status())
                        .small()
                        .color(pal().accent_light),
                );
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            ui.label(
                RichText::new(
                    "ИИ-обработка RVC доступна в сборках для Windows и Linux.",
                )
                .small()
                .color(pal().dim),
            );
            if self.ai_scan_rx.is_some() || self.ai_install_rx.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let text = if self.ai_install_rx.is_some() {
                        self.ai_install_progress
                            .lock()
                            .ok()
                            .map(|state| {
                                if state.stage.is_empty() {
                                    "Устанавливаем модель…".to_string()
                                } else if state.total > 0 {
                                    format!(
                                        "{} {:.0}% ({:.1} / {:.0} МБ)",
                                        state.stage,
                                        state.downloaded as f64 * 100.0 / state.total as f64,
                                        state.downloaded as f64 / 1_048_576.0,
                                        state.total as f64 / 1_048_576.0
                                    )
                                } else {
                                    state.stage.clone()
                                }
                            })
                            .unwrap_or_else(|| "Устанавливаем модель…".into())
                    } else {
                        "Проверяем файлы и SHA-256 в фоне…".to_string()
                    };
                    ui.label(text);
                });
            }
            if !self.ai_message.is_empty() {
                ui.label(
                    RichText::new(&self.ai_message)
                        .small()
                        .color(pal().accent_light),
                );
            }
        });

        let catalog_models = self.ai_catalog.clone();
        let catalog_loading = self.ai_catalog_rx.is_some();
        let catalog_error = self.ai_catalog_error.clone();
        card(
            ui,
            &format!(
                "Верифицированные модели с GitHub · {}",
                catalog_models.len()
            ),
            |ui| {
                ui.label(RichText::new("Список автоматически синхронизируется с моделями из GitHub. Приложение показывает только проверенные опубликованные лицензии и SHA-256 файлов. Кнопка «Установить и включить» сама скачает исходную модель, проверит SHA-256, преобразует её в .bpk и включит ИИ-голос. Общие файлы HuBERT и RMVPE скачиваются один раз.").small().color(pal().dim));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!catalog_loading, egui::Button::new("Обновить каталог"))
                        .clicked()
                    {
                        self.start_ai_catalog_fetch();
                    }
                    ui.hyperlink_to("Открыть каталог на GitHub", ai_models::CATALOG_PAGE_URL);
                });
                if catalog_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Получаем каталог с GitHub…");
                    });
                }
                if !catalog_error.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "{} · показан последний загруженный список",
                            catalog_error
                        ))
                        .small()
                        .color(Color32::from_rgb(238, 164, 94)),
                    );
                }
                if !catalog_models.is_empty() {
                    for model in &catalog_models {
                        ui.separator();
                        ui.label(
                            RichText::new(&model.name)
                                .strong()
                                .color(pal().accent_light),
                        );
                        if !model.description.is_empty() {
                            ui.label(RichText::new(&model.description).small().color(pal().dim));
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Авторы и публикатор:");
                            for (index, author) in model.authors.iter().enumerate() {
                                if index > 0 {
                                    ui.label(",");
                                }
                                if !author.profile_url.is_empty() {
                                    let label = if author.tag.is_empty() {
                                        author.name.clone()
                                    } else {
                                        author.tag.clone()
                                    };
                                    ui.hyperlink_to(label, &author.profile_url);
                                } else {
                                    ui.label(&author.name);
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("Лицензия: {}", model.license.spdx));
                            ui.hyperlink_to("текст лицензии", &model.license.url);
                            ui.label("·");
                            ui.hyperlink_to("релиз", &model.source.release_url);
                            ui.label("·");
                            ui.hyperlink_to("репозиторий", &model.source.url);
                        });
                        let compatibility = if model.compatibility.voice_mixer == "native-package" {
                            "Готовый пакет Voice Mixer"
                        } else {
                            "Конвертация RVC → .bpk выполняется автоматически"
                        };
                        ui.label(
                            RichText::new(format!(
                                "{} · {} · {}",
                                model.format, model.source.tag, compatibility
                            ))
                            .small()
                            .color(pal().dim),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for artifact in &model.artifacts {
                                ui.hyperlink_to(
                                    format!(
                                        "{} · {:.1} МиБ",
                                        artifact.name,
                                        artifact.size as f64 / 1_048_576.0
                                    ),
                                    &artifact.url,
                                );
                            }
                        });
                        ui.label(
                            RichText::new(format!(
                                "Коммит релиза: {}",
                                &model.source.commit[..model.source.commit.len().min(12)]
                            ))
                            .small()
                            .color(pal().dim),
                        );
                        let installed = self.ai_models.iter().any(|item| {
                            item.manifest
                                .as_ref()
                                .is_some_and(|manifest| manifest.id == model.id)
                        });
                        if installed {
                            let enabled = self.cfg.ai_voice_enabled
                                && self.cfg.ai_voice_model == model.id;
                            let label = if enabled {
                                "Включена"
                            } else {
                                "Включить"
                            };
                            if ui
                                .add_enabled(!enabled, egui::Button::new(label))
                                .on_hover_text("Сразу выбрать модель и включить ИИ-голос")
                                .clicked()
                            {
                                self.activate_ai_model_by_id(&model.id);
                                self.ai_message = format!(
                                    "Модель «{}» включена для ИИ-голоса",
                                    model.name
                                );
                            }
                        } else if model.compatibility.voice_mixer == "conversion-required" {
                            let busy = self.ai_install_rx.is_some()
                                || !self.ai_pending_installs.is_empty();
                            if ui
                                .add_enabled(!busy, egui::Button::new("Установить и включить"))
                                .on_hover_text(
                                    "Скачать модель, проверить SHA-256, преобразовать в .bpk и включить ИИ-голос",
                                )
                                .clicked()
                            {
                                self.start_ai_catalog_install(model.clone());
                            }
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Проверка каталога подтверждает метаданные и целостность файлов, но не заменяет соблюдение лицензии и прав на исходный голос.").small().color(pal().dim));
                } else if !catalog_loading && catalog_error.is_empty() {
                    ui.label("В каталоге пока нет опубликованных моделей.");
                }
            },
        );

        let installed = self
            .ai_models
            .iter()
            .filter(|model| model.manifest.is_some())
            .count();
        if self.ai_models.is_empty() {
            card(ui, "Установленные модели", |ui| {
                ui.label("Моделей пока нет. Выберите модель в каталоге выше и нажмите «Установить и включить», либо перетащите в окно папку с исходной моделью .pth или готовый пакет. После загрузки и преобразования ИИ-голос включится сам.");
                ui.label(
                    RichText::new(format!("Папка: {}", self.cfg.ai_models_path().display()))
                        .small()
                        .color(pal().dim),
                );
            });
        } else {
            let model_rows = self
                .ai_models
                .iter()
                .map(|model| {
                    (
                        model.directory.clone(),
                        model
                            .directory
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("модель")
                            .to_string(),
                        model.manifest.as_ref().map(|manifest| manifest.id.clone()),
                        model.manifest.as_ref().map(|manifest| {
                            format!(
                                "{} · v{} · {}",
                                manifest.name, manifest.version, manifest.license
                            )
                        }),
                        model.error.clone(),
                        model.raw_checkpoint.clone(),
                    )
                })
                .collect::<Vec<_>>();
            card(
                ui,
                &format!("Установленные модели · {installed} проверено"),
                |ui| {
                    for (path, directory, id, summary, error, raw_checkpoint) in model_rows {
                        ui.horizontal(|ui| {
                            if let (Some(id), Some(summary)) = (id, summary) {
                                let selected = self.ai_selected_model.as_deref() == Some(&id);
                                if ui.selectable_label(selected, summary).clicked() {
                                    self.activate_ai_model_by_id(&id);
                                    self.ai_message = "Модель выбрана, ИИ-голос включён".into();
                                }
                            } else if let Some(checkpoint) = raw_checkpoint {
                                ui.colored_label(
                                    pal().accent_light,
                                    format!("{directory}: найдена исходная RVC-модель"),
                                );
                                if ui
                                    .add_enabled(
                                        !ai_busy,
                                        egui::Button::new("Преобразовать и включить"),
                                    )
                                    .on_hover_text(format!(
                                        "Исходная модель: {}. Приложение само преобразует её в пакет Voice Mixer, скачает общие файлы при необходимости и включит ИИ-голос.",
                                        checkpoint.display()
                                    ))
                                    .clicked()
                                {
                                    self.start_ai_raw_folder_convert(path.clone());
                                }
                            } else {
                                ui.colored_label(
                                    RED,
                                    format!(
                                        "{directory}: {}",
                                        error.unwrap_or_else(|| "пакет не прошёл проверку".into())
                                    ),
                                );
                            }
                        });
                    }
                },
            );
        }

        if self.ai_selected_model.is_none() {
            self.ai_selected_model = self.ai_models.iter().find_map(|model| {
                model
                    .manifest
                    .as_ref()
                    .filter(|manifest| manifest.id == self.cfg.ai_voice_model)
                    .map(|manifest| manifest.id.clone())
            });
        }
        let selected_model = self.ai_selected_model.clone().and_then(|id| {
            self.ai_models.iter().find_map(|model| {
                model
                    .manifest
                    .as_ref()
                    .filter(|manifest| manifest.id == id)
                    .cloned()
            })
        });
        if let Some(model) = selected_model {
            if !self
                .cfg
                .ai_model_presets
                .iter()
                .any(|preset| preset.model_id == model.id)
            {
                let id = format!("ai-{}-1", model.id);
                self.cfg.ai_model_presets.push(ai_models::ModelPreset {
                    id: id.clone(),
                    model_id: model.id.clone(),
                    name: "По умолчанию".into(),
                    ..Default::default()
                });
                self.ai_selected_preset = Some(id.clone());
                self.cfg.ai_voice_preset = id;
                self.cfg.ai_voice_model = model.id.clone();
            }
            ui.label(
                RichText::new(format!("Источник: {}", model.source))
                    .small()
                    .color(pal().dim),
            );
            let preset_ids = self
                .cfg
                .ai_model_presets
                .iter()
                .filter(|preset| preset.model_id == model.id)
                .map(|preset| (preset.id.clone(), preset.name.clone()))
                .collect::<Vec<_>>();
            if self
                .ai_selected_preset
                .as_ref()
                .is_none_or(|id| !preset_ids.iter().any(|(candidate, _)| candidate == id))
            {
                self.ai_selected_preset = preset_ids.first().map(|(id, _)| id.clone());
            }
            if let Some(id) = self.ai_selected_preset.clone() {
                self.cfg.ai_voice_model = model.id.clone();
                self.cfg.ai_voice_preset = id;
            }
            card(
                ui,
                "Настройки и пресеты модели",
                |ui| {
                    if preset_ids.is_empty() {
                        ui.label("У этой модели пока нет пресетов.");
                    } else {
                        let mut selected = self.ai_selected_preset.clone().unwrap_or_default();
                        egui::ComboBox::from_id_salt(("ai_model_preset", &model.id))
                            .selected_text(
                                preset_ids
                                    .iter()
                                    .find(|(id, _)| *id == selected)
                                    .map(|(_, name)| name.as_str())
                                    .unwrap_or("Выберите пресет"),
                            )
                            .show_ui(ui, |ui| {
                                for (id, name) in &preset_ids {
                                    ui.selectable_value(&mut selected, id.clone(), name);
                                }
                            });
                        if selected != self.ai_selected_preset.clone().unwrap_or_default() {
                            self.ai_selected_preset = Some(selected);
                            self.cfg.ai_voice_preset =
                                self.ai_selected_preset.clone().unwrap_or_default();
                        }
                        if let Some(index) = self.cfg.ai_model_presets.iter().position(|preset| {
                            preset.id == self.ai_selected_preset.as_deref().unwrap_or("")
                        }) {
                            ui.horizontal(|ui| {
                                ui.label("Название");
                                ui.text_edit_singleline(&mut self.cfg.ai_model_presets[index].name);
                            });
                            let settings = &mut self.cfg.ai_model_presets[index].settings;
                            slider_row(
                                ui,
                                "Сдвиг высоты",
                                &mut settings.pitch_shift,
                                -12.0..=12.0,
                                " полутона",
                                1.0,
                            );
                            pct_row(
                                ui,
                                "Выравнивание громкости с микрофоном",
                                &mut settings.rms_mix_rate,
                                0.0..=1.0,
                            );
                            ui.horizontal(|ui| {
                                ui.label("ID говорящего");
                                ui.add(
                                    egui::DragValue::new(&mut settings.speaker_id).range(0..=255),
                                );
                            });
                            ui.label(RichText::new("Оставьте 0 для обычной одно-голосой модели. На много-голосых RVC моделях выберите нужный ID.").small().color(pal().dim));
                            ui.label(RichText::new("Параметры применяются к следующему аудиоблоку. Выбор другой модели перезагружает её на движке Vulkan или CPU.").small().color(pal().dim));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Новый пресет").clicked() {
                            let mut number = 1;
                            let id = loop {
                                let candidate = format!("ai-{}-{number}", model.id);
                                if !self
                                    .cfg
                                    .ai_model_presets
                                    .iter()
                                    .any(|preset| preset.id == candidate)
                                {
                                    break candidate;
                                }
                                number += 1;
                            };
                            self.cfg.ai_model_presets.push(ai_models::ModelPreset {
                                id: id.clone(),
                                model_id: model.id.clone(),
                                name: format!("Пресет {number}"),
                                ..Default::default()
                            });
                            self.ai_selected_preset = Some(id.clone());
                            self.cfg.ai_voice_model = model.id.clone();
                            self.cfg.ai_voice_preset = id;
                        }
                        if !preset_ids.is_empty() && ui.button("Дублировать").clicked() {
                            if let Some(current) = self
                                .cfg
                                .ai_model_presets
                                .iter()
                                .find(|preset| {
                                    preset.id == self.ai_selected_preset.as_deref().unwrap_or("")
                                })
                                .cloned()
                            {
                                let mut number = 1;
                                let id = loop {
                                    let candidate = format!("ai-{}-{number}", model.id);
                                    if !self
                                        .cfg
                                        .ai_model_presets
                                        .iter()
                                        .any(|preset| preset.id == candidate)
                                    {
                                        break candidate;
                                    }
                                    number += 1;
                                };
                                let mut copy = current;
                                copy.id = id.clone();
                                copy.name = format!("{} (копия)", copy.name);
                                self.cfg.ai_model_presets.push(copy);
                                self.ai_selected_preset = Some(id.clone());
                                self.cfg.ai_voice_model = model.id.clone();
                                self.cfg.ai_voice_preset = id;
                            }
                        }
                        if !preset_ids.is_empty() && ui.button("Удалить пресет").clicked()
                        {
                            if let Some(id) = &self.ai_selected_preset {
                                self.cfg.ai_model_presets.retain(|preset| preset.id != *id);
                                self.ai_selected_preset = None;
                            }
                        }
                    });
                },
            );
        }

        card(ui, "Ручная установка", |ui| {
            ui.label("RVC-пакет содержит model.json, generator.bpk и generator.json. Общие файлы HuBERT и RMVPE хранятся один раз в папке моделей и скачиваются автоматически. Готовый пакет можно выбрать через «Выбрать папку модели…» или перетащить в окно. Приложение перепроверит файлы и установит пакет без запуска скриптов.");
            ui.hyperlink_to(
                "Открыть папку моделей",
                format!(
                    "file:///{}",
                    self.cfg
                        .ai_models_path()
                        .display()
                        .to_string()
                        .replace('\\', "/")
                ),
            );
            ui.label(RichText::new("Первая загрузка RVC-модели может занять несколько секунд. При отставании обработки приложение сохраняет увеличенную задержку и отбрасывает самые старые блоки, чтобы не смешивать сухой микрофон с ИИ-голосом.").small().color(pal().dim));
        });
    }

    /// Перерегистрировать глобальные горячие клавиши по текущему конфигу.
    fn sync_hotkeys(&mut self, paused: bool) {
        let Some(m) = self.hk.as_ref() else {
            return;
        };
        if !self.hk_regs.is_empty() {
            let _ = m.unregister_all(&self.hk_regs);
            self.hk_regs.clear();
        }
        let mut map: HashMap<u32, Act> = HashMap::new();
        self.hk_msgs.clear();
        if !paused {
            let mut want: Vec<(String, Act, String)> = Vec::new();
            for x in self.cfg.sounds.iter() {
                if !x.key.is_empty() {
                    want.push((x.key.clone(), Act::Sound(x.id), x.name.clone()));
                }
            }
            for x in &self.cfg.binds {
                if !x.key.is_empty() {
                    want.push((
                        x.key.clone(),
                        Act::Action(x.action.clone()),
                        action_label(&self.cfg, &x.action),
                    ));
                }
            }
            for (key, act, label) in want {
                match key.parse::<HotKey>() {
                    Ok(hk) => {
                        if map.contains_key(&hk.id()) {
                            self.hk_msgs.push(format!(
                                "{key} ({label}): сочетание уже занято другим пунктом"
                            ));
                            continue;
                        }
                        match m.register(hk) {
                            Ok(()) => {
                                map.insert(hk.id(), act);
                                self.hk_regs.push(hk);
                            }
                            Err(e) => self.hk_msgs.push(format!("{key} ({label}): {e}")),
                        }
                    }
                    Err(e) => self.hk_msgs.push(format!("{key} ({label}): {e}")),
                }
            }
        }
        *self.hk_map.lock().unwrap() = map;
    }

    /// Обработка нажатия при назначении бинда.
    fn handle_capture(&mut self, ctx: &egui::Context) {
        let Some(t) = self.capture else {
            return;
        };
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
            {
                if key == egui::Key::Escape {
                    self.capture = None;
                    self.capture_msg.clear();
                    return;
                }
                let Some(name) = key_name(key) else {
                    continue;
                };
                let mut parts: Vec<String> = Vec::new();
                if modifiers.ctrl {
                    parts.push("Ctrl".into());
                }
                if modifiers.alt {
                    parts.push("Alt".into());
                }
                if modifiers.shift {
                    parts.push("Shift".into());
                }
                if parts.is_empty() && !is_fkey(&name) && !self.cfg.pad_allow_bare {
                    self.capture_msg =
                        "Добавьте Ctrl, Alt или Shift (без них только F1–F24; одиночные клавиши включаются в «Настройки» → Soundpad)".into();
                    continue;
                }
                parts.push(name);
                let combo = parts.join("+");
                match t {
                    Target::Sound(i) => {
                        if let Some(x) = self.cfg.sounds.get_mut(i) {
                            x.key = combo;
                        }
                    }
                    Target::Bind(i) => {
                        if let Some(x) = self.cfg.binds.get_mut(i) {
                            x.key = combo;
                        }
                    }
                }
                self.capture = None;
                self.capture_msg.clear();
                return;
            }
        }
    }

    fn key_button(&mut self, ui: &mut egui::Ui, target: Target, key: &str) {
        let capturing = self.capture == Some(target);
        let label = if capturing {
            "нажмите сочетание…".to_string()
        } else if key.is_empty() {
            "бинд: не задан".to_string()
        } else {
            key.replace('+', "  +  ")
        };
        let btn = egui::Button::new(RichText::new(label).color(if capturing {
            Color32::WHITE
        } else {
            pal().accent_light
        }))
        .selected(capturing);
        if ui.add(btn).clicked() {
            self.capture = if capturing { None } else { Some(target) };
            self.capture_msg.clear();
        }
        if !key.is_empty() && !capturing && ui.small_button("сбросить").clicked() {
            match target {
                Target::Sound(i) => {
                    if let Some(x) = self.cfg.sounds.get_mut(i) {
                        x.key.clear();
                    }
                }
                Target::Bind(i) => {
                    if let Some(x) = self.cfg.binds.get_mut(i) {
                        x.key.clear();
                    }
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.ui_header(ui, true);
        if cfg!(windows) {
            self.ui_update_banner(ui);
        }
        self.ui_navigation_row(ui);
        self.ui_page(ui);
    }

    fn ui_header(&mut self, ui: &mut egui::Ui, compact: bool) {
        let info = self.shared.info.lock().unwrap().clone();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let title = if compact {
                    "Voice Mixer"
                } else {
                    tab_title(self.tab)
                };
                ui.label(RichText::new(title).size(25.0).strong());
                if info.out_status != "Остановлено" {
                    ui.label(RichText::new(&info.out_status).small().color(pal().dim));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (txt, col) = if self.cfg.running {
                    ("Остановить", RED)
                } else {
                    ("Запустить", pal().accent)
                };
                let btn = egui::Button::new(RichText::new(txt).strong().color(Color32::WHITE))
                    .fill(col)
                    .rounding(8.0)
                    .min_size(vec2(120.0, 36.0));
                if ui.add(btn).clicked() {
                    self.cfg.running = !self.cfg.running;
                    self.telemetry.record_feature("mixer");
                }
                if notification_bell_button(
                    ui,
                    self.notifications.unread_count(),
                    self.tab == Tab::News,
                )
                .clicked()
                {
                    self.tab = Tab::News;
                    self.record_tab_usage(Tab::News);
                }
                let (status, color) = if self.cfg.running {
                    ("В эфире", GREEN)
                } else {
                    ("Остановлено", pal().dim)
                };
                status_dot(ui, color, status, true);
            });
        });
        ui.add_space(14.0);
    }

    fn new_year_visuals_active(&self) -> bool {
        self.effective_theme == "Новый год"
    }

    fn refresh_effective_theme(&mut self, ctx: &egui::Context, force: bool) {
        let wanted = effective_theme_name(&self.cfg.theme, self.season_clock.current_moment());
        if force || wanted != self.effective_theme {
            self.effective_theme = wanted;
            set_theme(&self.effective_theme);
            apply_style(ctx);
        }
    }

    fn paint_new_year_overlay(&self, ctx: &egui::Context) {
        if !self.new_year_visuals_active() {
            return;
        }
        let avoid_right = if custom_titlebar_enabled(self.cfg.native_window_frame) {
            132.0
        } else {
            0.0
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("new_year_garland"),
        ));
        let time = ctx.input(|input| input.time) as f32;
        winter_ui::paint_garland(&painter, ctx.screen_rect(), time, avoid_right);
    }

    fn recap_year(&self) -> Option<i32> {
        let moment = self.season_clock.current_moment();
        recap_tab_visible(moment)
            .then(|| seasonal_time::recap_year(moment))
            .flatten()
    }

    fn ui_year_recap(&mut self, ui: &mut egui::Ui) {
        let Some(year) = self.recap_year() else {
            year_recap::show_unavailable(ui);
            return;
        };
        let usage = self.stats.as_ref().map(|stats| stats.snapshot(year));
        let started = self.stats.as_ref().map(|stats| stats.collection_started());
        year_recap::show(
            ui,
            &self.cfg,
            usage.as_ref(),
            year,
            self.season_clock.source(),
            started.as_deref(),
        );
        self.ui_star_check(ui);
    }

    fn ui_star_check(&mut self, ui: &mut egui::Ui) {
        card(ui, "Звезда GitHub", |ui| {
            match self.star_check.state() {
                github_star::StarCheckState::Idle => {
                    ui.label("Проверьте, добавлена ли звезда с вашего GitHub-аккаунта.");
                    if ui.button("Проверить звезду").clicked() {
                        let _ = self.star_check.begin_check();
                    }
                }
                github_star::StarCheckState::RequestingDeviceCode => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Запрашиваю код авторизации у GitHub…");
                    });
                    if ui.button("Отменить").clicked() {
                        self.star_check.cancel();
                    }
                }
                github_star::StarCheckState::AwaitingAuthorization {
                    user_code,
                    verification_uri,
                } => {
                    ui.label("Откройте GitHub и введите код, чтобы подтвердить аккаунт.");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(user_code).size(22.0).strong());
                        ui.hyperlink_to("Открыть GitHub", verification_uri);
                    });
                    if ui.button("Отменить").clicked() {
                        self.star_check.cancel();
                    }
                }
                github_star::StarCheckState::Starred => {
                    ui.label("Вы поставили звезду репозиторию Voice Mixer.");
                    if ui.button("Проверить ещё раз").clicked() {
                        let _ = self.star_check.begin_check();
                    }
                }
                github_star::StarCheckState::NotStarred => {
                    ui.label("На этом аккаунте звезда репозитория не найдена.");
                    if ui.button("Проверить ещё раз").clicked() {
                        let _ = self.star_check.begin_check();
                    }
                }
                github_star::StarCheckState::Error(message) => {
                    ui.label(RichText::new(message).color(RED));
                    if ui.button("Попробовать снова").clicked() {
                        let _ = self.star_check.begin_check();
                    }
                }
            }
        });
    }

    fn ui_window_titlebar(&mut self, ui: &mut egui::Ui) {
        if !custom_titlebar_enabled(self.cfg.native_window_frame) {
            return;
        }

        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(bar, 6.0, pal().card);
        painter.rect_stroke(bar, 6.0, Stroke::new(1.0_f32, pal().border));
        let content = bar.shrink2(vec2(8.0, 4.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let control_size = vec2(36.0, 30.0);
                let title_width = (ui.available_width()
                    - control_size.x * 3.0
                    - ui.spacing().item_spacing.x * 3.0)
                    .max(100.0);
                let title = ui.allocate_response(vec2(title_width, 30.0), Sense::click_and_drag());
                let title = title.on_hover_cursor(egui::CursorIcon::Grab);
                let painter = ui.painter();
                painter.text(
                    title.rect.left_center() + vec2(2.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    "Voice Mixer",
                    egui::FontId::proportional(14.0),
                    pal().accent_light,
                );
                if self.new_year_visuals_active() {
                    winter_ui::paint_title_snowflake(
                        painter,
                        title.rect.right_center() - vec2(12.0, 0.0),
                        ui.input(|input| input.time) as f32,
                        pal().accent_light,
                    );
                }
                if title.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                if titlebar_control(ui, control_size, "Свернуть", TitlebarIcon::Minimize).clicked()
                {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                let maximized = ui
                    .ctx()
                    .input(|input| input.viewport().maximized.unwrap_or(false));
                let icon = if maximized {
                    TitlebarIcon::Restore
                } else {
                    TitlebarIcon::Maximize
                };
                let label = if maximized {
                    "Восстановить"
                } else {
                    "Развернуть"
                };
                if titlebar_control(ui, control_size, label, icon).clicked() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                if titlebar_control(ui, control_size, "Закрыть", TitlebarIcon::Close).clicked()
                {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
        ui.add_space(6.0);
    }

    fn ui_navigation_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tab, label) in navigation_items() {
                let response = nav_button(ui, tab, label, self.tab == tab, 108.0, 38.0);
                if response.clicked() {
                    self.tab = tab;
                    self.record_tab_usage(tab);
                }
            }
            if self.recap_year().is_some()
                && nav_button(
                    ui,
                    Tab::Recap,
                    "Итоги года",
                    self.tab == Tab::Recap,
                    108.0,
                    38.0,
                )
                .clicked()
            {
                self.tab = Tab::Recap;
                self.record_tab_usage(Tab::Recap);
            }
            self.handle_support_button(ui);
        });
        ui.add_space(10.0);
    }

    fn ui_navigation(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 9.0, pal().accent);
                for (index, height) in [10.0, 18.0, 13.0].into_iter().enumerate() {
                    let x = rect.left() + 9.0 + index as f32 * 8.0;
                    painter.line_segment(
                        [
                            egui::pos2(x, rect.center().y - height * 0.5),
                            egui::pos2(x, rect.center().y + height * 0.5),
                        ],
                        Stroke::new(2.0_f32, Color32::WHITE),
                    );
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("Voice Mixer").size(18.0).strong());
                    ui.label(RichText::new("Аудиопульт").small().color(pal().dim));
                });
            });
            ui.add_space(28.0);
            for (tab, label) in navigation_items() {
                let response =
                    nav_button(ui, tab, label, self.tab == tab, ui.available_width(), 42.0);
                if response.clicked() {
                    self.tab = tab;
                    self.record_tab_usage(tab);
                }
                ui.add_space(4.0);
            }
            if self.recap_year().is_some()
                && nav_button(
                    ui,
                    Tab::Recap,
                    "Итоги года",
                    self.tab == Tab::Recap,
                    ui.available_width(),
                    42.0,
                )
                .clicked()
            {
                self.tab = Tab::Recap;
                self.record_tab_usage(Tab::Recap);
            }
            ui.add_space(8.0);
            self.handle_support_button(ui);
            ui.add_space(16.0);
            ui.separator();
            ui.label(RichText::new("Выход").size(11.0).strong().color(pal().dim));
            let output = if self.cfg.output.is_empty() {
                "Не выбран"
            } else {
                self.cfg.output.as_str()
            };
            ui.label(RichText::new(output).small().color(pal().accent_light));
            if self.new_year_visuals_active() {
                ui.add_space(6.0);
                let width = ui.available_width();
                let height = ui.available_height().clamp(0.0, 126.0);
                if height >= 74.0 {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    winter_ui::paint_sidebar_tree(ui.painter(), rect);
                }
            }
        });
    }

    fn handle_support_button(&mut self, ui: &mut egui::Ui) {
        let response = donate_button(ui, self.tab == Tab::Donate);
        if response.clicked() {
            self.support_animation = Some(donate::SupportAnimation::new(
                response.rect.left_center() + vec2(19.0, 0.0),
                ui.input(|i| i.time),
            ));
            self.tab = Tab::Donate;
            self.record_tab_usage(Tab::Donate);
        }
    }

    fn ui_page(&mut self, ui: &mut egui::Ui) {
        if self.tab != Tab::Donate {
            self.support_animation = None;
        }
        match self.tab {
            Tab::Mixer => self.ui_mixer(ui),
            Tab::Mic => self.ui_mic(ui),
            Tab::Voices => self.ui_voices(ui),
            Tab::Pad => self.ui_pad(ui),
            Tab::Binds => self.ui_binds(ui),
            Tab::Settings => self.ui_settings(ui),
            Tab::Recap => self.ui_year_recap(ui),
            Tab::Donate => self.ui_donate(ui),
            Tab::News => self.ui_notifications(ui),
            Tab::Support => {
                let token = self.auth.token();
                self.support_center.ui(ui, token.as_deref());
            }
        }
    }

    fn ui_notifications(&mut self, ui: &mut egui::Ui) {
        let token = self.auth.token();
        if self.notifications.ui(ui, token.as_deref()) {
            self.cfg.notification_read_ids = self.notifications.read_ids();
        }
    }

    fn ui_mixer(&mut self, ui: &mut egui::Ui) {
        let info = self.shared.info.lock().unwrap().clone();
        let shared = self.shared.clone();

        card(ui, "Студийный пульт", |ui| {
            ui.columns(4, |cols| {
                let idx = info
                    .active_mic_idx
                    .filter(|&i| i < self.cfg.mics.len())
                    .or_else(|| self.cfg.mics.iter().position(|m| m.enabled))
                    .unwrap_or(0);
                if let Some(mic) = self.cfg.mics.get_mut(idx) {
                    console_strip(
                        &mut cols[0],
                        "Микрофон",
                        Some((&mut mic.volume, 5.0)),
                        Some(if mic.muted { 0.0 } else { shared.mic.level() }),
                    );
                }
                if let Some(a) = self.cfg.apps.get_mut(self.mixer_app) {
                    let level = shared
                        .apps
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(exe, _)| exe.eq_ignore_ascii_case(&a.exe))
                        .map_or(0.0, |(_, s)| s.level());
                    console_strip(
                        &mut cols[1],
                        "Приложения",
                        Some((&mut a.volume, 5.0)),
                        Some(if a.enabled { level } else { 0.0 }),
                    );
                } else {
                    let mut unavailable = 0.0;
                    cols[1].add_enabled_ui(false, |ui| {
                        console_strip(ui, "Приложения", Some((&mut unavailable, 5.0)), Some(0.0));
                    });
                }
                let application = egui::ComboBox::from_id_salt("console_app")
                    .width(54.0)
                    .truncate()
                    .selected_text(self.cfg.apps.get(self.mixer_app).map_or(
                        "Нет приложений",
                        |a| if a.label.is_empty() { &a.exe } else { &a.label },
                    ));
                application.show_ui(&mut cols[1], |ui| {
                    for (i, a) in self.cfg.apps.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.mixer_app,
                            i,
                            if a.label.is_empty() { &a.exe } else { &a.label },
                        );
                    }
                });
                console_strip(
                    &mut cols[2],
                    "Soundpad",
                    Some((&mut self.cfg.pad_volume, 3.0)),
                    None,
                );
                console_strip(&mut cols[3], "Общий микс", None, Some(shared.out_level()));
            });
            ui.label(RichText::new("100% — исходная громкость. Индикаторы показывают уровень сигнала отдельно от усиления.").small().color(pal().dim));
        });

        // ── Итоговый уровень ──
        card(ui, "Итоговый уровень", |ui| {
            let level = shared.out_level().clamp(0.0, 1.0);
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
            let painter = ui.painter();
            let segment = rect.width() / 36.0;
            for i in 0..36 {
                let t = (i + 1) as f32 / 36.0;
                let lit = t <= level.sqrt();
                let color = if !lit {
                    pal().border
                } else if t > 0.92 {
                    RED
                } else if t > 0.76 {
                    YELLOW
                } else {
                    pal().accent_light
                };
                let start = rect.left_top() + vec2(i as f32 * segment, 0.0);
                painter.rect_filled(
                    egui::Rect::from_min_size(start, vec2((segment - 2.0).max(0.0), 28.0)),
                    2.0,
                    color,
                );
            }
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("mixer_output")
                    .selected_text(if self.cfg.output.is_empty() {
                        "Выбрать выход"
                    } else {
                        self.cfg.output.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for device in &info.out_devices {
                            ui.selectable_value(&mut self.cfg.output, device.clone(), device);
                        }
                    });
                let label = if self.cfg.monitor_on {
                    "Выключить прослушивание"
                } else {
                    "Слышать микс"
                };
                if ui
                    .add(egui::Button::new(label).selected(self.cfg.monitor_on))
                    .clicked()
                {
                    self.cfg.monitor_on = !self.cfg.monitor_on;
                }
                if self.cfg.monitor_on && !info.monitor_status.is_empty() {
                    ui.label(&info.monitor_status);
                }
            });
        });

        // ── Микрофон (кратко) ──
        card(ui, "Микрофон", |ui| {
            let n = self.cfg.mics.len();
            let idx = info
                .active_mic_idx
                .filter(|&i| i < n)
                .unwrap_or_else(|| self.cfg.mics.iter().position(|m| m.enabled).unwrap_or(0));
            let title = self.cfg.mics[idx].title();
            ui.horizontal(|ui| {
                if info.active_mic_idx == Some(idx) {
                    status_dot(ui, GREEN, &format!("в работе: {title}"), true);
                } else {
                    status_dot(ui, pal().dim, "микрофон не найден", false);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Настроить…").clicked() {
                        self.mic_sel = idx;
                        self.tab = Tab::Mic;
                    }
                });
            });
            let m = &mut self.cfg.mics[idx];
            sliders(ui, &mut m.volume, &mut m.delay_ms);
            if mute_button(ui, m.muted, true) {
                m.muted = !m.muted;
            }
            ui.horizontal(|ui| {
                meter(
                    ui,
                    if m.muted { 0.0 } else { shared.mic.level() },
                    ui.available_width(),
                );
            });
            ui.label(
                RichText::new("Шумоподавление, фильтры, эквалайзер и компрессор настраиваются на вкладке «Микрофон».")
                    .small()
                    .color(pal().dim),
            );
        });

        // ── Приложения ──
        card(
            ui,
            "Приложения · звук также остаётся в ваших наушниках",
            |ui| {
                let mut remove: Option<usize> = None;
                let count = self.cfg.apps.len();
                for (i, a) in self.cfg.apps.iter_mut().enumerate() {
                    let (status, level) = shared
                        .apps
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(e, _)| e.eq_ignore_ascii_case(&a.exe))
                        .map(|(_, s)| (s.status.lock().unwrap().clone(), s.level()))
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        if mute_button(ui, !a.enabled, false) {
                            a.enabled = !a.enabled;
                        }
                        ui.label(RichText::new(&a.label).strong());
                        ui.label(RichText::new(&a.exe).small().color(pal().dim));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(ui, Ic::Close) {
                                remove = Some(i);
                            }
                            ui.label(RichText::new(&status).small().color(pal().dim));
                        });
                    });
                    sliders(ui, &mut a.volume, &mut a.delay_ms);
                    ui.horizontal(|ui| {
                        meter(ui, level, ui.available_width());
                    });
                    if i + 1 < count {
                        ui.add_space(4.0);
                        ui.separator();
                    }
                }
                if let Some(i) = remove {
                    self.cfg.apps.remove(i);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.new_app)
                            .hint_text("имя_процесса.exe")
                            .desired_width(180.0),
                    );
                    if ui.button("Добавить").clicked() && !self.new_app.trim().is_empty() {
                        let exe = self.new_app.trim().to_string();
                        add_app(&mut self.cfg, &exe, &exe);
                        self.new_app.clear();
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Быстро:").small().color(pal().dim));
                    for (label, exe) in PRESETS {
                        if ui.small_button(label).clicked() {
                            add_app(&mut self.cfg, label, exe);
                        }
                    }
                });
            },
        );
    }

    fn play_sound(&self, i: usize) {
        play_cfg_sound(&self.shared, &self.cfg, i);
    }

    fn ui_pad(&mut self, ui: &mut egui::Ui) {
        let shared = self.shared.clone();
        self.pad_playing = shared.pad.playback_snapshot();
        card(ui, "Soundpad · звуки в микс", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Добавить звуки…").clicked() {
                    if let Some(files) = rfd::FileDialog::new()
                        .add_filter("Аудио", &soundpad::EXTENSIONS)
                        .pick_files()
                    {
                        for f in files {
                            let path = f.to_string_lossy().to_string();
                            if add_sound(&mut self.cfg, &path) {
                                shared.pad.preload(&path);
                                self.telemetry.record_counter("soundpad_clips_added", 1);
                            }
                        }
                    }
                }
                if ui.button("Стоп всё").clicked() {
                    shared.pad.stop_all();
                }
                visible_checkbox(
                    ui,
                    &mut self.cfg.pad_exclusive,
                    "Новый звук останавливает предыдущий",
                );
                ui.label(
                    RichText::new(format!("играет: {}", shared.pad.playing()))
                        .small()
                        .color(pal().dim),
                );
            });
            pct_row(ui, "Общая громкость", &mut self.cfg.pad_volume, 0.0..=3.0);
            if self.capture.is_some() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Назначение бинда: нажмите сочетание клавиш").color(YELLOW),
                    );
                    if ui.small_button("Отмена").clicked() {
                        self.capture = None;
                        self.capture_msg.clear();
                    }
                });
            }
            ui.label(
                RichText::new(
                    "Перетащите файлы в окно или нажмите «Добавить звуки…» (mp3, wav, ogg, flac, m4a). \
                     Клик по плитке — играть, правый клик — переименовать, бинд, громкость, группа.",
                )
                .small()
                .color(pal().dim),
            );
            let st = shared.pad.status.lock().unwrap().clone();
            if !st.is_empty() {
                ui.label(RichText::new(st).small().color(RED));
            }
            if !self.capture_msg.is_empty() {
                ui.label(RichText::new(&self.capture_msg).small().color(YELLOW));
            }
        });

        let n = self.cfg.sounds.len();
        card(ui, &format!("Звуки · {n}"), |ui| {
            if n == 0 {
                ui.label(RichText::new("Пока пусто.").color(pal().dim));
                return;
            }

            // ── поиск и фильтры ──
            let mut groups: Vec<String> = self
                .cfg
                .sounds
                .iter()
                .map(|s| s.group.trim().to_string())
                .filter(|g| !g.is_empty())
                .collect();
            groups.sort();
            groups.dedup();
            if !self.pad_group.is_empty()
                && self.pad_group != NO_GROUP
                && !groups.contains(&self.pad_group)
            {
                self.pad_group.clear();
            }
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.pad_search)
                        .hint_text("Поиск: название, группа или бинд")
                        .desired_width(260.0),
                );
                if !self.pad_search.is_empty() && ui.small_button("сбросить").clicked() {
                    self.pad_search.clear();
                }
            });
            ui.horizontal_wrapped(|ui| {
                let sel_text = if self.pad_group.is_empty() {
                    "Все группы".to_string()
                } else if self.pad_group == NO_GROUP {
                    "Без группы".to_string()
                } else {
                    self.pad_group.clone()
                };
                egui::ComboBox::from_id_salt("pad_group")
                    .width(150.0)
                    .selected_text(sel_text)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.pad_group, String::new(), "Все группы");
                        ui.selectable_value(
                            &mut self.pad_group,
                            NO_GROUP.to_string(),
                            "Без группы",
                        );
                        for g in &groups {
                            ui.selectable_value(&mut self.pad_group, g.clone(), g.as_str());
                        }
                    });
                visible_checkbox(ui, &mut self.pad_sort, "по алфавиту");
                ui.selectable_value(&mut self.cfg.pad_view, "Плитки".to_string(), "Плитки");
                ui.selectable_value(&mut self.cfg.pad_view, "Список".to_string(), "Список");
                let pp_text = if self.cfg.pad_per_page == 0 {
                    "все".to_string()
                } else {
                    format!("по {}", self.cfg.pad_per_page)
                };
                egui::ComboBox::from_id_salt("pad_pp")
                    .width(80.0)
                    .selected_text(pp_text)
                    .show_ui(ui, |ui| {
                        for v in [12u32, 24, 48, 96, 0] {
                            let label = if v == 0 {
                                "все".to_string()
                            } else {
                                format!("по {v}")
                            };
                            ui.selectable_value(&mut self.cfg.pad_per_page, v, label);
                        }
                    });
            });

            // ── какие звуки показывать ──
            let q = self.pad_search.trim().to_lowercase();
            let mut vis: Vec<usize> = (0..n)
                .filter(|&i| {
                    let s = &self.cfg.sounds[i];
                    let g = s.group.trim();
                    let in_group = self.pad_group.is_empty()
                        || (self.pad_group == NO_GROUP && g.is_empty())
                        || g == self.pad_group;
                    in_group
                        && (q.is_empty()
                            || s.name.to_lowercase().contains(&q)
                            || g.to_lowercase().contains(&q)
                            || s.key.to_lowercase().contains(&q))
                })
                .collect();
            if self.pad_sort {
                vis.sort_by_key(|&i| self.cfg.sounds[i].name.to_lowercase());
            }

            // ── страницы ──
            let pp = self.cfg.pad_per_page as usize;
            let fsig = format!("{q}|{}|{}|{pp}", self.pad_group, self.pad_sort);
            if fsig != self.pad_filter_sig {
                self.pad_filter_sig = fsig;
                self.pad_page = 0;
            }
            let pages = if pp == 0 {
                1
            } else {
                ((vis.len() + pp - 1) / pp).max(1)
            };
            if self.pad_page >= pages {
                self.pad_page = pages - 1;
            }
            let (a, b) = if pp == 0 {
                (0, vis.len())
            } else {
                (
                    self.pad_page * pp,
                    ((self.pad_page + 1) * pp).min(vis.len()),
                )
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "найдено {} · страница {} из {}",
                        vis.len(),
                        self.pad_page + 1,
                        pages
                    ))
                    .small()
                    .color(pal().dim),
                );
                if pages > 1 {
                    if ui
                        .add_enabled(self.pad_page > 0, egui::Button::new("Назад"))
                        .clicked()
                    {
                        self.pad_page -= 1;
                    }
                    if ui
                        .add_enabled(self.pad_page + 1 < pages, egui::Button::new("Далее"))
                        .clicked()
                    {
                        self.pad_page += 1;
                    }
                }
            });
            ui.add_space(4.0);

            let items: Vec<usize> = vis[a..b].to_vec();
            if items.is_empty() {
                ui.label(RichText::new("Ничего не найдено.").color(pal().dim));
            } else if self.cfg.pad_view == "Список" {
                let last = items.len() - 1;
                for (k, &i) in items.iter().enumerate() {
                    self.sound_row(ui, i);
                    if k < last {
                        ui.add_space(2.0);
                        ui.separator();
                    }
                }
            } else {
                let width = ui.available_width();
                let cols = pad_columns(width);
                let tile_w = (width - 8.0 * (cols - 1) as f32) / cols as f32;
                egui::Grid::new("pad_tiles")
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        for (k, &i) in items.iter().enumerate() {
                            ui.push_id(self.cfg.sounds[i].id, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(tile_w);
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    self.sound_tile(ui, i, tile_w);
                                });
                            });
                            if (k + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            }
        });

        if let Some(i) = self.pad_remove.take() {
            if i < self.cfg.sounds.len() {
                self.cfg.sounds.remove(i);
            }
            self.capture = None;
        }
        ui.add_space(4.0);
        for m in &self.hk_msgs {
            ui.label(
                RichText::new(format!("Бинд не работает: {m}"))
                    .small()
                    .color(YELLOW),
            );
        }
    }

    /// Плитка звука: клик — играть, правый клик — настройки.
    fn sound_tile(&mut self, ui: &mut egui::Ui, i: usize, w: f32) {
        let (path, name, key, group) = {
            let s = &self.cfg.sounds[i];
            (
                s.path.clone(),
                s.name.clone(),
                s.key.clone(),
                s.group.trim().to_string(),
            )
        };
        let progress = self.pad_playing.get(&path).copied();
        let playing = progress.is_some();
        let capturing = self.capture == Some(Target::Sound(i));
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 60.0), Sense::click());
        let p = pal();
        let hover =
            ui.ctx()
                .animate_bool_with_time(resp.id, resp.hovered(), ui.style().animation_time);
        let fill = if playing {
            p.accent.linear_multiply(0.35)
        } else {
            donate::mix(p.card, p.accent, hover * 0.18)
        };
        let border = if capturing { YELLOW } else { p.accent_light };
        let border_width = if playing || capturing {
            1.8
        } else {
            1.25 + hover * 0.55
        };
        {
            let painter = ui.painter();
            painter.rect_filled(rect, 10.0, fill);
            painter.rect_stroke(rect, 10.0, Stroke::new(border_width, border));
            let clip = painter.with_clip_rect(rect.shrink2(vec2(6.0, 3.0)));
            clip.text(
                rect.left_top() + vec2(9.0, 5.0),
                egui::Align2::LEFT_TOP,
                &name,
                egui::FontId::proportional(14.0),
                Color32::WHITE,
            );
            let (sub, sub_col) = if capturing {
                ("нажмите сочетание…".to_string(), YELLOW)
            } else if key.is_empty() {
                ("без бинда".to_string(), p.dim)
            } else {
                (key.clone(), p.accent_light)
            };
            clip.text(
                rect.left_bottom() + vec2(10.0, -22.0),
                egui::Align2::LEFT_BOTTOM,
                sub,
                egui::FontId::proportional(12.0),
                sub_col,
            );
        }
        if let Some(progress) = progress {
            let height = 3.0;
            let width = (w - 12.0) * progress.clamp(0.0, 1.0);
            let bar = egui::Rect::from_min_size(
                rect.left_bottom() + vec2(6.0, -height),
                vec2(width, height),
            );
            ui.painter().rect_filled(bar, 1.0, p.accent_light);
        }
        ui.painter().text(
            rect.left_bottom() + vec2(10.0, -5.0),
            egui::Align2::LEFT_BOTTOM,
            if playing { "Стоп" } else { "Играть" },
            egui::FontId::proportional(12.0),
            p.accent_light,
        );
        let group = if group.is_empty() {
            "без группы"
        } else {
            &group
        };
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!(
                "{name}\n{path}\nГруппа: {group}\nПравый клик — настройки звука"
            ));
        let toggle = resp.clicked();
        resp.context_menu(|ui| self.sound_menu(ui, i));
        if percent_control(
            ui,
            &mut self.cfg.sounds[i].volume,
            0.0..=3.0,
            "Громкость клипа",
        ) {
            self.shared
                .pad
                .set_playing_volume(&path, self.cfg.sounds[i].volume);
        }
        if toggle {
            if playing {
                self.shared.pad.stop(&path);
            } else {
                self.play_sound(i);
            }
        }
    }

    fn sound_menu(&mut self, ui: &mut egui::Ui, i: usize) {
        ui.set_min_width(270.0);
        ui.label(RichText::new("Название").small().color(pal().dim));
        ui.add(TextEdit::singleline(&mut self.cfg.sounds[i].name).desired_width(250.0));
        ui.label(RichText::new("Группа").small().color(pal().dim));
        ui.add(
            TextEdit::singleline(&mut self.cfg.sounds[i].group)
                .hint_text("без группы")
                .desired_width(250.0),
        );
        ui.horizontal(|ui| {
            ui.label("Громкость");
            ui.add(
                egui::Slider::new(&mut self.cfg.sounds[i].volume, 0.0..=3.0)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    .custom_parser(|s| {
                        s.trim()
                            .trim_end_matches('%')
                            .parse::<f64>()
                            .ok()
                            .map(|x| x / 100.0)
                    }),
            );
        });
        visible_checkbox(
            ui,
            &mut self.cfg.sounds[i].looped,
            "зациклить (повторное нажатие — стоп)",
        );
        ui.horizontal(|ui| {
            ui.label("Режим");
            mode_combo(ui, ("pad_mode_menu", i), &mut self.cfg.sounds[i].exclusive);
        });
        ui.horizontal(|ui| {
            let key = self.cfg.sounds[i].key.clone();
            self.key_button(ui, Target::Sound(i), &key);
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Играть").clicked() {
                self.play_sound(i);
            }
            if ui.button("Удалить звук").clicked() {
                self.pad_remove = Some(i);
                ui.close_menu();
            }
        });
    }

    /// Строка звука в режиме «Список».
    fn sound_row(&mut self, ui: &mut egui::Ui, i: usize) {
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.cfg.sounds[i].name).desired_width(170.0));
            if ui.button("Играть").clicked() {
                self.play_sound(i);
            }
            let key = self.cfg.sounds[i].key.clone();
            self.key_button(ui, Target::Sound(i), &key);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_btn(ui, Ic::Close) {
                    self.pad_remove = Some(i);
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Громкость");
            ui.add(
                egui::Slider::new(&mut self.cfg.sounds[i].volume, 0.0..=3.0)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    .custom_parser(|s| {
                        s.trim()
                            .trim_end_matches('%')
                            .parse::<f64>()
                            .ok()
                            .map(|x| x / 100.0)
                    }),
            );
            visible_checkbox(ui, &mut self.cfg.sounds[i].looped, "зациклить");
            mode_combo(ui, ("pad_mode_row", i), &mut self.cfg.sounds[i].exclusive);
            ui.add(
                TextEdit::singleline(&mut self.cfg.sounds[i].group)
                    .hint_text("группа")
                    .desired_width(100.0),
            );
        });
        ui.label(
            RichText::new(&self.cfg.sounds[i].path)
                .small()
                .color(pal().dim),
        );
    }

    /// Плашка об обновлении над вкладками.
    fn ui_update_banner(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        match self.upd.get() {
            update::State::Available(rel) => {
                if self.upd_dismissed == rel.version {
                    return;
                }
                card(
                    ui,
                    &format!("Доступна версия {}", rel.version),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!(
                                "{} → {} · {:.1} МБ",
                                update::CURRENT,
                                rel.version,
                                rel.size as f64 / 1_000_000.0
                            ));
                            if ui.button("Обновить").clicked() {
                                self.upd.install(ctx.clone(), rel.clone());
                            }
                            if ui.button("Релиз на GitHub").clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(rel.page.clone()));
                            }
                            if ui.button("Позже").clicked() {
                                self.upd_dismissed = rel.version.clone();
                            }
                        });
                        if !rel.notes.trim().is_empty() {
                            ui.collapsing("Что изменилось", |ui| {
                                ui.label(RichText::new(&rel.notes).small().color(pal().dim));
                            });
                        }
                    },
                );
            }
            update::State::Downloading { version, progress } => {
                card(
                    ui,
                    &format!("Загрузка версии {version}"),
                    |ui| {
                        ui.add(
                            egui::ProgressBar::new(progress.percent() / 100.0).show_percentage(),
                        );
                        ui.label(format!(
                            "{:.1} / {:.1} МБ",
                            progress.downloaded as f64 / 1_000_000.0,
                            progress.total as f64 / 1_000_000.0
                        ));
                    },
                );
            }
            update::State::Ready(v) => {
                card(
                    ui,
                    &format!("Версия {v} установлена"),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Чтобы пользоваться ею, перезапустите программу.");
                            if ui.button("Перезапустить сейчас").clicked() {
                                match update::restart(false) {
                                    Ok(()) => request_quit(&ctx),
                                    Err(e) => self.upd_msg = e,
                                }
                            }
                        });
                        if !self.upd_msg.is_empty() {
                            ui.label(RichText::new(&self.upd_msg).small().color(RED));
                        }
                    },
                );
            }
            _ => {}
        }
    }

    /// Вкладка «Микрофон»: список микрофонов-кнопок и настройки выбранного.
    fn ui_mic(&mut self, ui: &mut egui::Ui) {
        let info = self.shared.info.lock().unwrap().clone();
        let shared = self.shared.clone();
        let n = self.cfg.mics.len();
        if n == 0 {
            return;
        }
        if self.mic_sel >= n {
            self.mic_sel = n - 1;
        }
        let sel = self.mic_sel;
        let is_active = info.active_mic_idx == Some(sel);

        // ── список микрофонов ──
        card(ui, "Микрофоны · по приоритету", |ui| {
            ui.label(
                RichText::new(
                    "Используется первый включённый и подключённый микрофон из списка. Нажмите на микрофон, чтобы настроить его: у каждого свои громкость, фильтры, шумоподавление и обработка.",
                )
                .small()
                .color(pal().dim),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for i in 0..n {
                    let (title, name, enabled) = {
                        let m = &self.cfg.mics[i];
                        (m.title(), m.name.trim().to_lowercase(), m.enabled)
                    };
                    let connected = name.is_empty()
                        || info
                            .in_devices
                            .iter()
                            .any(|d| d.to_lowercase().contains(&name));
                    let active = info.active_mic_idx == Some(i);
                    let (col, filled) = if active {
                        (GREEN, true)
                    } else if connected {
                        (pal().accent_light, true)
                    } else {
                        (pal().dim, false)
                    };
                    let is_sel = sel == i;
                    let text_col = if is_sel {
                        Color32::WHITE
                    } else if enabled {
                        Color32::LIGHT_GRAY
                    } else {
                        pal().dim
                    };
                    let btn = egui::Button::new(
                        RichText::new(format!("{}. {}", i + 1, title)).color(text_col),
                    )
                    .selected(is_sel)
                    .rounding(8.0);
                    ui.horizontal(|ui| {
                        dot(ui, col, filled);
                        if ui.add(btn).clicked() {
                            self.mic_sel = i;
                        }
                    });
                }
            });
            ui.add_space(4.0);
            let mut added: Option<MicCfg> = None;
            egui::ComboBox::from_id_salt("mic_add")
                .selected_text("+ Добавить микрофон")
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(false, "Микрофон Windows по умолчанию")
                        .clicked()
                    {
                        added = Some(MicCfg::default());
                    }
                    for d in &info.in_devices {
                        if d.to_lowercase().contains("line") {
                            continue;
                        }
                        if ui.selectable_label(false, d.as_str()).clicked() {
                            added = Some(MicCfg {
                                name: d.clone(),
                                ..Default::default()
                            });
                        }
                    }
                });
            if let Some(m) = added {
                self.cfg.mics.push(m);
                self.mic_sel = self.cfg.mics.len() - 1;
            }
        });

        // ── выбранный микрофон: порядок, имя ──
        let title = self.cfg.mics[sel].title();
        let mut remove = false;
        let mut shift: Option<isize> = None;
        card(ui, &title, |ui| {
            ui.horizontal(|ui| {
                visible_checkbox(ui, &mut self.cfg.mics[sel].enabled, "Включён");
                if is_active {
                    status_dot(ui, GREEN, "в работе", true);
                } else {
                    status_dot(ui, pal().dim, "не используется", false);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if n > 1 && icon_btn(ui, Ic::Close) {
                        remove = true;
                    }
                    if sel + 1 < n && icon_btn(ui, Ic::Down) {
                        shift = Some(1);
                    }
                    if sel > 0 && icon_btn(ui, Ic::Up) {
                        shift = Some(-1);
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Название");
                ui.add(
                    TextEdit::singleline(&mut self.cfg.mics[sel].label)
                        .hint_text("необязательно")
                        .desired_width(200.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Устройство");
                ui.add(
                    TextEdit::singleline(&mut self.cfg.mics[sel].name)
                        .hint_text("часть имени, пусто — по умолчанию")
                        .desired_width(240.0),
                );
            });
            if self.cfg.mics[sel].name.trim().is_empty() {
                ui.label(
                    RichText::new("Пустое имя: микрофон Windows по умолчанию (устройство с кабелем вывода пропускается, чтобы звук не зациклился).")
                        .small()
                        .color(pal().dim),
                );
            }
            if !is_active {
                ui.label(
                    RichText::new("Сейчас этот микрофон не используется: настройки применятся, когда он станет активным.")
                        .small()
                        .color(pal().dim),
                );
            }
        });
        if remove {
            self.cfg.mics.remove(sel);
            self.mic_sel = sel.min(self.cfg.mics.len().saturating_sub(1));
            return;
        }
        if let Some(d) = shift {
            let other = (sel as isize + d) as usize;
            self.cfg.mics.swap(sel, other);
            self.mic_sel = other;
            return;
        }

        responsive_pair_with_min(ui, 320.0, |ui, left| {
            if left {
                card(ui, "Уровень", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    sliders(ui, &mut m.volume, &mut m.delay_ms);
                    slider_row(
                        ui,
                        "Усиление на входе",
                        &mut m.input_gain_db,
                        -20.0..=30.0,
                        " дБ",
                        0.5,
                    );
                    visible_checkbox(ui, &mut m.muted, "Микрофон выключен (mute)");
                    if is_active {
                        ui.horizontal(|ui| {
                            meter(ui, shared.mic.level(), ui.available_width());
                        });
                    }
                });
            } else {
                card(ui, "Фильтры", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    visible_checkbox(ui, &mut m.invert_phase, "Инвертировать фазу");
                    visible_checkbox(ui, &mut m.mono, "Слить в моно");
                    visible_checkbox(
                        ui,
                        &mut m.hpf_on,
                        "Фильтр низких частот (убирает гул и «бубнёж»)",
                    );
                    ui.add_enabled_ui(m.hpf_on, |ui| {
                        slider_row(ui, "Частота среза", &mut m.hpf_hz, 20.0..=400.0, " Гц", 5.0);
                        visible_checkbox(ui, &mut m.hpf_steep, "Круче (24 дБ на октаву вместо 12)");
                    });
                });
            }
        });

        responsive_pair_with_min(ui, 320.0, |ui, left| {
            if left {
                card(ui, "Гейт по уровню", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    visible_checkbox(
                        ui,
                        &mut m.lgate_on,
                        "Глушить микрофон, пока сигнал тише порога",
                    );
                    ui.add_enabled_ui(m.lgate_on, |ui| {
                        slider_row(
                            ui,
                            "Порог",
                            &mut m.lgate_threshold_db,
                            -70.0..=-10.0,
                            " дБ",
                            1.0,
                        );
                        slider_row(
                            ui,
                            "Удержание",
                            &mut m.lgate_hold_ms,
                            0.0..=1000.0,
                            " мс",
                            10.0,
                        );
                        slider_row(
                            ui,
                            "Глубина подавления",
                            &mut m.lgate_depth_db,
                            6.0..=80.0,
                            " дБ",
                            1.0,
                        );
                    });
                    ui.label(
                RichText::new(
                    "Работает и без шумоподавления: по громкости, а не по распознаванию голоса.",
                )
                .small()
                .color(pal().dim),
            );
                });
            } else {
                card(ui, "Шумоподавление · RNNoise", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    visible_checkbox(ui, &mut m.denoise_on, "Шумоподавление");
                    ui.add_enabled_ui(m.denoise_on, |ui| {
                pct_row(ui, "Сила", &mut m.denoise_amount, 0.0..=1.0);
                visible_checkbox(ui, &mut m.denoise_strong, "Усиленное: два прохода подряд (сильнее давит шум)");
                ui.label(
                    RichText::new("Убирает фоновый шум, шум вентиляторов и стук клавиш. Добавляет ~10 мс к задержке микрофона.")
                        .small()
                        .color(pal().dim),
                );
                ui.add_space(4.0);
                visible_checkbox(ui, &mut m.gate_on, "Гейт по голосу: глушить микрофон, пока вы молчите");
                ui.add_enabled_ui(m.gate_on, |ui| {
                    pct_row(ui, "Порог голоса", &mut m.gate_threshold, 0.05..=0.95);
                    slider_row(ui, "Удержание", &mut m.gate_hold_ms, 0.0..=600.0, " мс", 10.0);
                    slider_row(ui, "Глубина подавления", &mut m.gate_depth_db, 6.0..=80.0, " дБ", 1.0);
                    slider_row(ui, "Скорость открытия", &mut m.gate_attack_ms, 1.0..=50.0, " мс", 1.0);
                    slider_row(ui, "Скорость закрытия", &mut m.gate_release_ms, 10.0..=500.0, " мс", 5.0);
                });
                if is_active {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Голос сейчас").small().color(pal().dim));
                        vad_bar(ui, shared.mic.vad_level(), m.gate_threshold, ui.available_width());
                    });
                    ui.label(
                        RichText::new("Жёлтая черта — порог. Пока полоса ниже неё, гейт закрыт. Подберите порог так, чтобы при разговоре полоса уверенно заходила за черту.")
                            .small()
                            .color(pal().dim),
                    );
                }
            });
                });
            }
        });

        responsive_pair_with_min(ui, 320.0, |ui, left| {
            if left {
                // ── эквалайзер ──
                card(ui, "Эквалайзер", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    visible_checkbox(ui, &mut m.eq_on, "Трёхполосный эквалайзер");
                    ui.add_enabled_ui(m.eq_on, |ui| {
                        slider_row(
                            ui,
                            "Низкие (200 Гц)",
                            &mut m.eq_low_db,
                            -12.0..=12.0,
                            " дБ",
                            0.5,
                        );
                        slider_row(
                            ui,
                            "Средние (1,5 кГц)",
                            &mut m.eq_mid_db,
                            -12.0..=12.0,
                            " дБ",
                            0.5,
                        );
                        slider_row(
                            ui,
                            "Высокие (6 кГц)",
                            &mut m.eq_high_db,
                            -12.0..=12.0,
                            " дБ",
                            0.5,
                        );
                        if ui.small_button("Сбросить полосы").clicked() {
                            m.eq_low_db = 0.0;
                            m.eq_mid_db = 0.0;
                            m.eq_high_db = 0.0;
                        }
                    });
                });
            } else {
                // ── компрессор ──
                card(ui, "Компрессор", |ui| {
                    let m = &mut self.cfg.mics[sel];
                    visible_checkbox(ui, &mut m.comp_on, "Выравнивать громкость (компрессор)");
                    ui.add_enabled_ui(m.comp_on, |ui| {
                        slider_row(
                            ui,
                            "Порог",
                            &mut m.comp_threshold_db,
                            -60.0..=0.0,
                            " дБ",
                            1.0,
                        );
                        slider_row(
                            ui,
                            "Степень сжатия",
                            &mut m.comp_ratio,
                            1.0..=20.0,
                            " : 1",
                            0.5,
                        );
                        slider_row(ui, "Атака", &mut m.comp_attack_ms, 1.0..=100.0, " мс", 1.0);
                        slider_row(
                            ui,
                            "Восстановление",
                            &mut m.comp_release_ms,
                            10.0..=1000.0,
                            " мс",
                            10.0,
                        );
                        slider_row(
                            ui,
                            "Компенсация громкости",
                            &mut m.comp_makeup_db,
                            0.0..=24.0,
                            " дБ",
                            0.5,
                        );
                        if is_active {
                            ui.label(
                                RichText::new(format!(
                                    "Сейчас сжимает на {:.1} дБ",
                                    shared.mic.comp_gr_db()
                                ))
                                .small()
                                .color(pal().accent_light),
                            );
                        }
                    });
                });
            }
        });

        ui.add_space(4.0);
        if ui.button("Сбросить настройки этого микрофона").clicked()
        {
            let m = &mut self.cfg.mics[sel];
            let (name, label, enabled) = (m.name.clone(), m.label.clone(), m.enabled);
            *m = MicCfg::default();
            m.name = name;
            m.label = label;
            m.enabled = enabled;
        }
    }

    /// Вкладка «Поддержать»: QR и кнопка DonateX, виджеты цели и топа донатеров, наши платформы.
    fn ui_donate(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.tex_loaded {
            self.tex_donate_qr = donate::load_png(&ctx, "donate_qr", donate::DONATE_QR);
            self.tex_platforms = donate::PLATFORMS
                .iter()
                .map(|p| p.qr.and_then(|b| donate::load_png(&ctx, p.name, b)))
                .collect();
            self.tex_loaded = true;
        }
        let open = |url: &str| ctx.open_url(egui::OpenUrl::new_tab(url));

        let now = ui.input(|i| i.time);
        let reveal = match &self.support_animation {
            Some(animation) if animation.active(now) => {
                let p = pal();
                animation.paint(&ctx, now, p.accent, p.accent_light);
                animation.reveal(now)
            }
            _ => {
                self.support_animation = None;
                1.0
            }
        };
        if reveal == 0.0 {
            return;
        }
        ui.scope(|ui| {
            ui.set_opacity(reveal);
            ui.add_space(16.0 * (1.0 - reveal));
            egui::Frame::none().inner_margin(16.0).show(ui, |ui| {
                let background = ui.painter().add(egui::Shape::Noop);
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Поддержать Voice Mixer").size(24.0).strong().color(Color32::WHITE));
                ui.label(RichText::new("Voice Mixer бесплатный и с открытым исходным кодом. Донаты помогают развивать программу.").color(Color32::WHITE));
                let rect = ui.min_rect().expand(16.0);
                let p = pal();
                donate::gradient_at(ui.painter(), background, rect, 14.0, donate::mix(p.bg, p.accent, 0.55), donate::mix(p.bg, p.accent_light, 0.35));
            });
            ui.add_space(10.0);
            responsive_pair(ui, |ui, left| {
                if left {
                    card(ui, "DonateX", |ui| {
                        if let Some(tex) = &self.tex_donate_qr {
                            let size = ui.available_width().min(184.0);
                            if clickable_image(
                                ui,
                                egui::Image::from_texture((tex.id(), tex.size_vec2()))
                                    .fit_to_exact_size(vec2(size, size)),
                                "Открыть DonateX",
                            )
                            .clicked()
                            {
                                open(donate::DONATE_URL);
                            }
                        }
                        ui.label("Отсканируйте QR-код или откройте страницу доната. Voice Mixer не обрабатывает и не хранит платёжные данные.");
                        if ui.add(egui::Button::new(RichText::new("Поддержать на DonateX").strong().color(Color32::WHITE))
                            .fill(pal().accent).min_size(vec2(0.0, 34.0))).clicked()
                        {
                            open(donate::DONATE_URL);
                        }
                    });
                } else {
                    self.donate.ui(ui, pal().card, pal().dim);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Обновить данные").clicked() {
                            self.donate.refresh();
                        }
                        ui.hyperlink_to("Цель на DonateX", donate::GOAL_WIDGET_URL);
                        ui.hyperlink_to("Топ на DonateX", donate::TOP_WIDGET_URL);
                    });
                    ui.add_space(10.0);
                }
            });
            let p = pal();
            egui::Frame::none()
                .fill(p.card)
                .stroke(Stroke::new(1.0_f32, p.accent))
                .rounding(14.0).inner_margin(16.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Мы в сети").size(20.0).strong().color(p.accent_light));
                    for (i, platform) in donate::PLATFORMS.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            if let Some(Some(tex)) = self.tex_platforms.get(i) {
                                let size = tex.size_vec2();
                                let scale = platform.qr_size / size.x.max(size.y);
                                let width = (size.x * scale).min(ui.available_width());
                                if clickable_image(
                                    ui,
                                    egui::Image::from_texture((tex.id(), size)).fit_to_exact_size(
                                        vec2(width, width * size.y / size.x),
                                    ),
                                    "Открыть страницу",
                                )
                                .clicked()
                                {
                                    open(platform.url);
                                }
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!("{}  {}", platform.icon, platform.name))
                                        .strong(),
                                );
                                ui.label(platform.handle);
                                ui.hyperlink_to("Открыть профиль", platform.url);
                            });
                        });
                    }
                });
        });
    }

    /// Сохранить выбранный голос как новый пресет.
    fn voice_duplicate(&mut self) {
        let Some(v) = self
            .cfg
            .voices
            .iter()
            .find(|v| v.id == self.cfg.voice_active)
            .cloned()
        else {
            return;
        };
        let mut n = 1;
        let id = loop {
            let candidate = format!("user-{n}");
            if !self.cfg.voices.iter().any(|x| x.id == candidate) {
                break candidate;
            }
            n += 1;
        };
        let mut c = v;
        c.id = id.clone();
        c.name = format!("{} (копия)", c.name);
        c.builtin = false;
        self.cfg.voices.push(c);
        self.cfg.voice_active = id;
        self.telemetry.record_counter("voice_presets_created", 1);
    }

    /// Вернуть значения голоса к стандартным (для пользовательского пресета: к голосу-шаблону или к нейтральным).
    fn voice_reset(&mut self, idx: usize) {
        let (id, name, builtin, base) = {
            let v = &self.cfg.voices[idx];
            (v.id.clone(), v.name.clone(), v.builtin, v.base.clone())
        };
        let key = if base.is_empty() {
            id.clone()
        } else {
            base.clone()
        };
        let mut d = config::default_voice(&key).unwrap_or_default();
        d.id = id;
        d.name = name;
        d.builtin = builtin;
        d.base = base;
        self.cfg.voices[idx] = d;
    }

    /// Вкладка «Голоса»: пресеты смены голоса и их настройки.
    fn ui_voices(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.ai_voice_tab, false, "Обычные голоса");
            ui.selectable_value(&mut self.ai_voice_tab, true, "ИИ-модели");
        });
        ui.separator();
        if self.ai_voice_tab {
            self.ui_ai_models(ui);
            return;
        }
        // ── включение и выбор ──
        card(ui, "Смена голоса", |ui| {
            visible_checkbox(ui, &mut self.cfg.voice_enabled, "Включить смену голоса");
            let active_name = self
                .cfg
                .voices
                .iter()
                .find(|v| v.id == self.cfg.voice_active)
                .map(|v| v.name.clone())
                .unwrap_or_default();
            ui.label(
                RichText::new(format!(
                    "Выбран голос: {active_name}. Он применяется к микрофону, который сейчас используется, и добавляет примерно 10–40 мс к задержке. Результат удобно слушать через «Прослушивание» (вкладка «Настройки»)."
                ))
                .small()
                .color(pal().dim),
            );
            ui.add_space(4.0);
            let ids: Vec<(String, String)> = self
                .cfg
                .voices
                .iter()
                .map(|v| (v.id.clone(), v.name.clone()))
                .collect();
            let enabled = self.cfg.voice_enabled;
            ui.horizontal_wrapped(|ui| {
                for (id, name) in &ids {
                    let active = *id == self.cfg.voice_active;
                    let (rect, resp) = ui.allocate_exact_size(vec2(118.0, 38.0), Sense::click());
                    let hover = ui.ctx().animate_bool_with_time(
                        resp.id,
                        resp.hovered(),
                        ui.style().animation_time,
                    );
                    let fill = if active {
                        if enabled {
                            pal().accent
                        } else {
                            pal().accent.linear_multiply(0.45)
                        }
                    } else {
                        donate::mix(pal().card, pal().accent, hover * 0.2)
                    };
                    ui.painter().rect_filled(rect, 10.0, fill);
                    ui.painter().rect_stroke(
                        rect,
                        10.0,
                        Stroke::new(
                            if active { 1.8 } else { 1.2 + hover * 0.6 },
                            pal().accent_light,
                        ),
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        name,
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                    if active && enabled {
                        ui.painter().circle_filled(
                            rect.right_top() + vec2(-10.0, 10.0),
                            4.0,
                            GREEN,
                        );
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
                    });
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("Выбрать голос «{name}»"))
                        .clicked()
                    {
                        self.cfg.voice_active = id.clone();
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Сохранить как новый пресет").clicked() {
                    self.voice_duplicate();
                }
                if ui.button("Сбросить все стандартные голоса").clicked()
                {
                    for v in self.cfg.voices.iter_mut().filter(|v| v.builtin) {
                        if let Some(d) = config::default_voice(&v.id) {
                            *v = d;
                        }
                    }
                }
            });
        });

        let Some(idx) = self
            .cfg
            .voices
            .iter()
            .position(|v| v.id == self.cfg.voice_active)
        else {
            return;
        };
        let title = format!("Голос · {}", self.cfg.voices[idx].name);
        let mut reset = false;
        let mut delete = false;
        card(ui, &title, |ui| {
            ui.horizontal(|ui| {
                if self.cfg.voices[idx].builtin {
                    ui.label(RichText::new("Стандартный голос").small().color(pal().dim));
                } else {
                    ui.label("Название");
                    ui.add(
                        TextEdit::singleline(&mut self.cfg.voices[idx].name).desired_width(180.0),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.cfg.voices[idx].builtin && ui.button("Удалить").clicked() {
                        delete = true;
                    }
                    if ui.button("Сбросить значения").clicked() {
                        reset = true;
                    }
                });
            });
        });

        responsive_pair(ui, |ui, left| {
            if left {
                card(ui, "Высота и тембр", |ui| {
                    let v = &mut self.cfg.voices[idx];
                    slider_row(
                        ui,
                        "Высота голоса",
                        &mut v.pitch_st,
                        -24.0..=24.0,
                        " полутонов",
                        0.5,
                    );
                    slider_row(
                        ui,
                        "Вибрато, частота",
                        &mut v.vibrato_hz,
                        0.0..=12.0,
                        " Гц",
                        0.1,
                    );
                    slider_row(
                        ui,
                        "Вибрато, глубина",
                        &mut v.vibrato_cents,
                        0.0..=100.0,
                        " цент",
                        1.0,
                    );
                    slider_row(
                        ui,
                        "Низкие (200 Гц)",
                        &mut v.tone_low_db,
                        -12.0..=12.0,
                        " дБ",
                        0.5,
                    );
                    slider_row(
                        ui,
                        "Средние (1,5 кГц)",
                        &mut v.tone_mid_db,
                        -12.0..=12.0,
                        " дБ",
                        0.5,
                    );
                    slider_row(
                        ui,
                        "Высокие (6 кГц)",
                        &mut v.tone_high_db,
                        -12.0..=12.0,
                        " дБ",
                        0.5,
                    );
                });
            } else {
                card(ui, "Автотюн", |ui| {
                    let v = &mut self.cfg.voices[idx];
                    visible_checkbox(
                        ui,
                        &mut v.autotune,
                        "Подтягивать голос к нотам выбранного строя",
                    );
                    ui.add_enabled_ui(v.autotune, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Тональность");
                    egui::ComboBox::from_id_salt("at_key")
                        .width(60.0)
                        .selected_text(NOTE_NAMES[v.at_key as usize % 12])
                        .show_ui(ui, |ui| {
                            for (i, k) in NOTE_NAMES.iter().enumerate() {
                                ui.selectable_value(&mut v.at_key, i as u8, *k);
                            }
                        });
                    ui.label("Лад");
                    egui::ComboBox::from_id_salt("at_scale")
                        .width(130.0)
                        .selected_text(SCALE_NAMES[(v.at_scale as usize).min(2)])
                        .show_ui(ui, |ui| {
                            for (i, k) in SCALE_NAMES.iter().enumerate() {
                                ui.selectable_value(&mut v.at_scale, i as u8, *k);
                            }
                        });
                });
                slider_row(ui, "Скорость подстройки", &mut v.at_speed_ms, 1.0..=200.0, " мс", 1.0);
                pct_row(ui, "Сила", &mut v.at_strength, 0.0..=1.0);
                ui.label(
                    RichText::new("Чем меньше скорость, тем «роботизированнее» звучит автотюн. Лучше всего работает на пении и протяжных звуках.")
                        .small()
                        .color(pal().dim),
                );
            });
                });
            }
        });

        voice_effects(ui, &mut self.cfg.voices[idx]);

        card(ui, "Итог", |ui| {
            let v = &mut self.cfg.voices[idx];
            pct_row(ui, "Эффект / исходный голос", &mut v.wet, 0.0..=1.0);
            slider_row(
                ui,
                "Громкость голоса",
                &mut v.out_db,
                -24.0..=12.0,
                " дБ",
                0.5,
            );
        });

        if reset {
            self.voice_reset(idx);
        }
        if delete {
            self.cfg.voices.remove(idx);
            self.cfg.voice_active = self
                .cfg
                .voices
                .first()
                .map(|v| v.id.clone())
                .unwrap_or_default();
        }
    }

    fn ui_binds(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "Бинды · глобальные горячие клавиши",
            |ui| {
                ui.label(
                RichText::new(
                    "Работают в любых окнах и играх, даже когда программа свёрнута в трей. \
                     Сочетания с Ctrl / Alt / Shift, например Ctrl+Alt+M. Бинды на звуки задаются на вкладке Soundpad.",
                )
                .small()
                .color(pal().dim),
            );
                ui.add_space(4.0);
                let opts = bind_actions(&self.cfg);
                let n = self.cfg.binds.len();
                if n == 0 {
                    ui.label(RichText::new("Биндов пока нет.").color(pal().dim));
                }
                let mut remove: Option<usize> = None;
                for i in 0..n {
                    ui.horizontal(|ui| {
                        let cur = self.cfg.binds[i].action.clone();
                        egui::ComboBox::from_id_salt(("bind_act", i))
                            .width(250.0)
                            .selected_text(action_label(&self.cfg, &cur))
                            .show_ui(ui, |ui| {
                                for (id, label) in &opts {
                                    if ui.selectable_label(cur == *id, label).clicked() {
                                        self.cfg.binds[i].action = id.clone();
                                    }
                                }
                            });
                        let key = self.cfg.binds[i].key.clone();
                        self.key_button(ui, Target::Bind(i), &key);
                        let fired = LAST_BIND.lock().unwrap().as_ref().is_some_and(|(act, at)| {
                            matches!(act, Act::Action(action) if action == &cur)
                                && at.elapsed() < Duration::from_millis(650)
                        });
                        if fired {
                            dot(ui, GREEN, true);
                            ui.ctx().request_repaint_after(Duration::from_millis(65));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(ui, Ic::Close) {
                                remove = Some(i);
                            }
                        });
                    });
                }
                if let Some(i) = remove {
                    self.cfg.binds.remove(i);
                    self.capture = None;
                }
                ui.add_space(4.0);
                if ui.button("+ Добавить бинд").clicked() {
                    self.cfg.binds.push(BindCfg::default());
                }
                if !self.capture_msg.is_empty() {
                    ui.label(RichText::new(&self.capture_msg).small().color(YELLOW));
                }
            },
        );
        for m in &self.hk_msgs {
            ui.label(
                RichText::new(format!("Бинд не работает: {m}"))
                    .small()
                    .color(YELLOW),
            );
        }
        if self.hk.is_none() {
            ui.label(
                RichText::new("Глобальные горячие клавиши недоступны в этой системе.")
                    .small()
                    .color(RED),
            );
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let info = self.shared.info.lock().unwrap().clone();
        let shared = self.shared.clone();
        let ctx = ui.ctx().clone();
        let active_theme = self.effective_theme.clone();
        let saved_theme = self.cfg.theme.clone();
        let festive_forced = seasonal_time::is_new_year_period(self.season_clock.current_moment());

        // ── Выход ──
        card(
            ui,
            "Выход · виртуальный кабель",
            |ui| {
                ui.horizontal(|ui| {
                    ui.label("Часть названия:");
                    ui.add(
                        TextEdit::singleline(&mut self.cfg.output)
                            .hint_text("выходное устройство")
                            .desired_width(190.0),
                    )
                    .on_hover_text("Показывать устройства, в названии которых есть этот текст");
                    egui::ComboBox::from_id_salt("out_pick")
                        .selected_text("Выбрать…")
                        .show_ui(ui, |ui| {
                            for d in &info.out_devices {
                                if ui.selectable_label(false, d).clicked() {
                                    self.cfg.output = d.clone();
                                }
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Итоговый уровень").small().color(pal().dim));
                    meter(ui, shared.out_level(), ui.available_width());
                });
            },
        );

        // ── Прослушивание ──
        card(
            ui,
            "Прослушивание · что уходит в Line 2",
            |ui| {
                visible_checkbox(
                    ui,
                    &mut self.cfg.monitor_on,
                    "Слышать итоговый микс в этом устройстве",
                );
                ui.horizontal(|ui| {
                    ui.label("Устройство для прослушивания:");
                    ui.add(TextEdit::singleline(&mut self.cfg.monitor_device).desired_width(190.0));
                    egui::ComboBox::from_id_salt("mon_pick")
                        .selected_text("Выбрать…")
                        .show_ui(ui, |ui| {
                            for d in &info.out_devices {
                                if ui.selectable_label(false, d).clicked() {
                                    self.cfg.monitor_device = d.clone();
                                }
                            }
                        });
                });
                pct_row(
                    ui,
                    "Громкость прослушивания",
                    &mut self.cfg.monitor_volume,
                    0.0..=5.0,
                );
                if !info.monitor_status.is_empty() {
                    ui.label(RichText::new(&info.monitor_status).small().color(pal().dim));
                }
                ui.label(
                RichText::new("Музыка в наушниках играет ещё и напрямую, поэтому здесь она может звучать с эхом — для проверки баланса это нормально.")
                    .small()
                    .color(pal().dim),
            );
            },
        );

        responsive_pair(ui, |ui, left| {
            if left {
                card(ui, "Поведение Soundpad", |ui| {
                    visible_checkbox(
                        ui,
                        &mut self.cfg.pad_exclusive,
                        "Новый звук останавливает предыдущий (по умолчанию)",
                    );
                    ui.label(
                RichText::new("Для отдельного звука можно выбрать другой режим: правый клик по плитке или список → «Режим».")
                    .small()
                    .color(pal().dim),
            );
                    visible_checkbox(
                        ui,
                        &mut self.cfg.pad_allow_bare,
                        "Разрешить бинды звуков без Ctrl, Alt и Shift",
                    );
                    ui.label(
                RichText::new("Одиночная клавиша перестанет работать в других программах, пока бинд задан. F1–F24 всегда разрешены.")
                    .small()
                    .color(pal().dim),
            );
                    pct_row(
                        ui,
                        "Громкость новых звуков",
                        &mut self.cfg.pad_default_volume,
                        0.0..=3.0,
                    );
                });
            } else {
                card(ui, "Оформление", |ui| {
                    visible_checkbox(
                        ui,
                        &mut self.cfg.native_window_frame,
                        "Использовать стандартную рамку Windows",
                    );
                    ui.label(
                        RichText::new("Системные кнопки и границы окна вместо рамки Voice Mixer.")
                            .small()
                            .color(pal().dim),
                    );
                    ui.separator();
                    fonts::picker(ui, &mut self.cfg.interface_font);
                    ui.separator();
                    ui.label(
                        RichText::new("Тема оформления")
                            .strong()
                            .color(pal().accent_light),
                    );
                    if festive_forced {
                        let restore = if saved_theme == "Новый год" {
                            "После 1 января останется тема «Новый год»."
                        } else {
                            "После 1 января вернётся сохранённая тема."
                        };
                        ui.label(
                            RichText::new(format!(
                                "Новый год сейчас включён автоматически — до 2 января. {restore}"
                            ))
                            .small()
                            .color(pal().accent_light),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (name, p) in THEMES.iter() {
                            let sel = active_theme == *name;
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(112.0, 34.0), Sense::click());
                            let hover = ui.ctx().animate_bool_with_time(
                                resp.id,
                                resp.hovered(),
                                ui.style().animation_time,
                            );
                            let painter = ui.painter();
                            let fill =
                                donate::mix(p.card, p.accent, if sel { 0.24 } else { hover * 0.2 });
                            painter.rect_filled(rect, 8.0, fill);
                            painter.rect_stroke(
                                rect,
                                8.0,
                                Stroke::new(
                                    if sel { 2.0_f32 } else { 1.2 + hover * 0.6 },
                                    p.accent_light,
                                ),
                            );
                            painter.circle_filled(
                                rect.left_center() + vec2(18.0, 0.0),
                                8.0,
                                p.accent,
                            );
                            painter.text(
                                rect.left_center() + vec2(34.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                *name,
                                egui::FontId::proportional(14.0),
                                Color32::WHITE,
                            );
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *name)
                            });
                            let hint = if festive_forced && *name != "Новый год" {
                                format!("Сохранить тему «{name}» на после праздников")
                            } else {
                                format!("Выбрать тему «{name}»")
                            };
                            let response = resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(hint);
                            if response.clicked() {
                                self.cfg.theme = name.to_string();
                            }
                        }
                    });
                });
            }
        });

        card(ui, "Профили и конфиги", |ui| {
            ui.label(
                RichText::new(
                    "Профиль хранит настройки устройств, звуков, биндов и темы. Экспортируйте конфиг, чтобы перенести его на другой компьютер.",
                )
                .small()
                .color(pal().dim),
            );
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.profile_name)
                        .hint_text("имя профиля")
                        .desired_width(180.0),
                );
                if ui.button("Сохранить как профиль").clicked() {
                    match self.cfg.save_profile(&self.profile_name) {
                        Ok(()) => {
                            self.telemetry.record_counter("profiles_saved", 1);
                            self.io_msg =
                                format!("Профиль «{}» сохранён", self.profile_name.trim());
                            self.profiles = Config::list_profiles();
                        }
                        Err(e) => self.io_msg = format!("Не удалось сохранить: {e}"),
                    }
                }
            });
            let mut load: Option<String> = None;
            let mut del: Option<String> = None;
            for p in &self.profiles {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(p).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_btn(ui, Ic::Close) {
                            del = Some(p.clone());
                        }
                        if ui.button("Загрузить").clicked() {
                            load = Some(p.clone());
                        }
                    });
                });
            }
            if let Some(name) = load {
                match Config::load_profile(&name) {
                    Ok(mut c) => {
                        c.running = self.cfg.running;
                        self.cfg = c;
                        self.io_msg = format!("Загружен профиль «{name}»");
                    }
                    Err(e) => self.io_msg = format!("Ошибка: {e}"),
                }
            }
            if let Some(name) = del {
                Config::delete_profile(&name);
                self.profiles = Config::list_profiles();
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Экспорт в файл…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("voice-mixer-config.toml")
                        .add_filter("Конфиг Voice Mixer", &["toml"])
                        .save_file()
                    {
                        let res = self
                            .cfg
                            .to_toml_string()
                            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
                        self.io_msg = match res {
                            Ok(()) => format!("Экспортировано: {}", path.display()),
                            Err(e) => format!("Не удалось экспортировать: {e}"),
                        };
                    }
                }
                if ui.button("Импорт из файла…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Конфиг Voice Mixer", &["toml"])
                        .pick_file()
                    {
                        let res = std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|s| Config::from_toml_str(&s));
                        match res {
                            Ok(mut c) => {
                                c.running = self.cfg.running;
                                self.cfg = c;
                                self.io_msg = "Конфиг импортирован".into();
                            }
                            Err(e) => self.io_msg = format!("Не удалось импортировать: {e}"),
                        }
                    }
                }
            });
            if !self.io_msg.is_empty() {
                ui.label(
                    RichText::new(&self.io_msg)
                        .small()
                        .color(pal().accent_light),
                );
            }
        });

        card(ui, "Учётная запись", |ui| {
            match self.auth.state() {
                auth::State::SignedIn { id: _, login } => {
                    ui.label(format!("Вход выполнен через GitHub как @{login}"));
                    ui.label(RichText::new("Аккаунт нужен для синхронизации объявлений и защиты функций сообщества.").small().color(pal().dim));
                    if ui.button("Выйти из аккаунта").clicked() {
                        self.resume_running = self.cfg.running;
                        self.cfg.running = false;
                        self.auth.logout();
                        self.authenticated = false;
                    }
                }
                _ => {
                    ui.label("Нет активного аккаунта GitHub.");
                }
            }
        });

        card(ui, "Диагностика", |ui| {
            let (ws, private) = proc_mem_mb();
            ui.label(format!(
                "Память Voice Mixer: {ws} МБ (приватная: {private} МБ)"
            ));
            ui.label(format!(
                "Кэш Soundpad: {:.0} МБ из {} МБ",
                self.shared.pad.cache_bytes() as f64 / 1_048_576.0,
                192
            ));
            ui.horizontal(|ui| {
                if ui.button("Очистить кэш звуков").clicked() {
                    self.shared.pad.clear_cache();
                }
                if cfg!(windows) && ui.button("Освободить память").clicked() {
                    trim_memory();
                }
            });
            ui.label(
                RichText::new("Приватная память — объём, занятый только Voice Mixer. Если он постоянно растёт, создайте обращение на GitHub.")
                    .small()
                    .color(pal().dim),
            );
        });

        if cfg!(windows) {
            card(ui, "Обновления", |ui| {
                ui.label(
                    RichText::new(format!("Текущая версия: {}", update::CURRENT))
                        .small()
                        .color(pal().dim),
                );
                let status = match self.upd.get() {
                    update::State::Idle => "Ещё не проверялось".to_string(),
                    update::State::Checking => "Проверка…".to_string(),
                    update::State::UpToDate => "У вас последняя версия".to_string(),
                    update::State::Available(r) => format!("Доступна версия {}", r.version),
                    update::State::Downloading { version, progress } => {
                        format!(
                            "Загрузка {version}: {:.0}% ({:.1}/{:.1} МБ)",
                            progress.percent(),
                            progress.downloaded as f64 / 1_000_000.0,
                            progress.total as f64 / 1_000_000.0
                        )
                    }
                    update::State::Ready(v) => format!("Версия {v} установлена, нужен перезапуск"),
                    update::State::Error(e) => format!("Ошибка: {e}"),
                };
                ui.label(RichText::new(status).strong().color(pal().accent_light));
                if ui.button("Проверить сейчас").clicked() {
                    self.upd_dismissed.clear();
                    self.upd_msg.clear();
                    self.upd.check(ctx.clone(), self.cfg.update_mode == "auto");
                }
                if matches!(self.upd.get(), update::State::Error(_)) {
                    ui.hyperlink_to(
                        "Открыть релизы на GitHub",
                        format!("https://github.com/{}/releases/latest", update::REPO),
                    );
                }
                visible_checkbox(
                    ui,
                    &mut self.cfg.update_check,
                    "Проверять обновления при запуске и раз в 6 часов",
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Установка").strong());
                    let sel = if self.cfg.update_mode == "auto" {
                        "автоматически"
                    } else {
                        "спрашивать"
                    };
                    egui::ComboBox::from_id_salt("upd_mode")
                        .selected_text(sel)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.cfg.update_mode,
                                "ask".to_string(),
                                "спрашивать",
                            );
                            ui.selectable_value(
                                &mut self.cfg.update_mode,
                                "auto".to_string(),
                                "автоматически",
                            );
                        });
                });
                ui.label(
                RichText::new(
                    "Voice Mixer загружает EXE из релизов проекта на GitHub и проверяет его по SHA-256. Новая версия заменит текущую после перезапуска. Для автоматической установки у релиза должна быть контрольная сумма.",
                )
                .small()
                .color(pal().dim),
            );
            });
        } else {
            card(ui, "Обновления", |ui| {
                ui.label(
                    RichText::new("Автообновление для Linux пока не включено. Новые версии можно установить из GitHub Releases.")
                        .small()
                        .color(pal().dim),
                );
                ui.hyperlink_to(
                    "Открыть релизы на GitHub",
                    format!("https://github.com/{}/releases", update::REPO),
                );
            });
        }

        // ── Настройки ──
        card(ui, "Настройки", |ui| {
            if visible_checkbox(
                ui,
                &mut self.autostart,
                if cfg!(windows) {
                    "Запускать вместе с Windows (свёрнутым в трей)"
                } else {
                    "Запускать при входе в систему"
                },
            )
            .changed()
            {
                self.autostart_error = set_autostart(self.autostart)
                    .err()
                    .map(|error| error.to_string());
                if self.autostart_error.is_some() {
                    self.autostart = autostart_enabled().unwrap_or(!self.autostart);
                }
            }
            if let Some(error) = &self.autostart_error {
                ui.colored_label(RED, format!("Не удалось настроить автозапуск: {error}"));
            }
            visible_checkbox(
                ui,
                &mut self.cfg.tray_on_close,
                if cfg!(windows) {
                    "Кнопка закрытия сворачивает программу в трей"
                } else {
                    "Закрытие окна сворачивает программу в трей"
                },
            );
            ui.label(
                RichText::new(format!("Конфиг: {}", Config::path().display()))
                    .small()
                    .color(pal().dim),
            );
        });
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.flush_cfg();
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let show = SHOW_REQUESTED.swap(false, Ordering::AcqRel) && !QUIT.load(Ordering::Relaxed);
        if show {
            VISIBLE.store(true, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        } else if !VISIBLE.load(Ordering::Relaxed) {
            // eframe всегда показывает окно после первого кадра, даже если оно
            // создано скрытым. Возвращаем его в трей до явного запроса показа.
            // Команда должна отправляться до ранних выходов экрана входа.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.refresh_effective_theme(ctx, false);
        if self.tab == Tab::Recap && self.recap_year().is_none() {
            self.tab = Tab::Mixer;
        }
        let auth_state = self.auth.state();
        match auth_state.clone() {
            auth::State::SignedIn { .. } => {
                if !self.authenticated {
                    self.authenticated = true;
                    self.cfg.running = self.resume_running;
                    self.resume_running = false;
                }
                self.auth.refresh_if_due();
            }
            _ => {
                if self.authenticated {
                    self.authenticated = false;
                    self.resume_running = false;
                    self.cfg.running = false;
                }
                if auth_state == auth::State::Checking && !VISIBLE.load(Ordering::Relaxed) {
                    ctx.request_repaint_after(Duration::from_millis(300));
                    return;
                }
                self.ui_auth_gate(ctx);
                self.paint_new_year_overlay(ctx);
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
        }

        self.poll_ai_model_scan(ctx);
        self.poll_ai_catalog(ctx);

        if let Some(token) = self.auth.token() {
            self.track_telemetry_counters();
            if let Some(day) = self
                .telemetry
                .send_if_due(self.cfg.telemetry_enabled, &token)
            {
                self.cfg.telemetry_last_day = day;
            }
        }
        if self.notifications.poll(ctx) {
            self.telemetry.record_error("notification_feed_failed");
        }

        let info = self.shared.info.lock().unwrap().clone();
        self.observe_error(
            "audio_output_unavailable",
            info.out_status.to_lowercase().contains("ошибка")
                || info.out_status.to_lowercase().contains("не найдено"),
        );
        let mic_status = self.shared.mic.status.lock().unwrap().to_lowercase();
        self.observe_error(
            "audio_input_unavailable",
            mic_status.contains("ошибка") || mic_status.contains("не найдено"),
        );
        self.observe_error(
            "pipewire_unavailable",
            cfg!(target_os = "linux")
                && mic_status.contains("pipewire")
                && mic_status.contains("ошибка"),
        );
        self.observe_error(
            "update_failed",
            matches!(self.upd.get(), update::State::Error(_)),
        );

        if ctx.input(|i| i.viewport().close_requested())
            && !QUIT.load(Ordering::Relaxed)
            && self.cfg.tray_on_close
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            VISIBLE.store(false, Ordering::Relaxed);
            self.flush_cfg();
            // вернуть память системе один раз при сворачивании в трей, и только если не играет звук
            if self.shared.pad.playing() == 0 {
                trim_memory();
            }
        }

        // изменения, сделанные горячими клавишами
        if self.dirty.swap(false, Ordering::Relaxed) {
            self.cfg = self.shared_cfg.lock().unwrap().clone();
            self.cfg_prev = self.cfg.clone();
        }
        self.handle_capture(ctx);

        // Папки моделей, перетащенные в окно, ставятся в очередь на проверку и установку.
        // Остальные поддерживаемые аудиофайлы по-прежнему добавляются в Soundpad.
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            if let Some(p) = f.path {
                let model_dirs = ai_models::discover_model_dirs(&p);
                if !model_dirs.is_empty() {
                    for directory in model_dirs {
                        self.start_ai_model_install(directory);
                    }
                    self.tab = Tab::Voices;
                    self.ai_voice_tab = true;
                    continue;
                }
                if p.is_dir() && ai_models::find_raw_rvc_checkpoint(&p).is_some() {
                    self.start_ai_raw_folder_convert(p.clone());
                    self.tab = Tab::Voices;
                    self.ai_voice_tab = true;
                    continue;
                }
                let is_raw_checkpoint = p.is_file()
                    && p.file_name()
                        .map(|name| name.to_string_lossy().to_ascii_lowercase().ends_with(".pth"))
                        .unwrap_or(false);
                if is_raw_checkpoint {
                    self.start_ai_raw_folder_convert(p.clone());
                    self.tab = Tab::Voices;
                    self.ai_voice_tab = true;
                    continue;
                }
                let path = p.to_string_lossy().to_string();
                if add_sound(&mut self.cfg, &path) {
                    self.shared.pad.preload(&path);
                    self.telemetry.record_counter("soundpad_clips_added", 1);
                    self.tab = Tab::Pad;
                } else if p.is_dir() {
                    self.ai_message =
                        "В перетащенной папке не найден ни model.json, ни исходная модель .pth."
                            .into();
                    self.tab = Tab::Voices;
                    self.ai_voice_tab = true;
                }
            }
        }

        // заранее декодируем звуки, когда стала известна частота вывода
        let rate = self
            .shared
            .pad
            .rate
            .load(std::sync::atomic::Ordering::Relaxed);
        if rate != 0 && rate != self.preloaded_rate {
            self.preloaded_rate = rate;
            for s in self.cfg.sounds.iter().filter(|s| !s.key.is_empty()) {
                self.shared.pad.preload(&s.path);
            }
        }

        // При входе в Windows Explorer может ещё не принять значок. Повторяем
        // регистрацию, не показывая окно и не меняя настройку закрытия.
        if self.tray.is_none()
            && !VISIBLE.load(Ordering::Relaxed)
            && Instant::now() >= self.next_tray_retry
        {
            self.tray = make_tray(ctx);
            self.next_tray_retry = Instant::now() + Duration::from_secs(2);
        }
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        // Рисуем уже в кадре показа, не дожидаясь обновления флага minimized от winit.
        let visible = VISIBLE.load(Ordering::Relaxed) && (show || !minimized);
        if visible {
            self.track_window_motion(ctx);
        }
        if visible && (show || !self.was_visible) {
            self.repaint_until = Some(Instant::now() + Duration::from_millis(350));
        }
        if VISIBLE.load(Ordering::Relaxed)
            && self
                .repaint_until
                .is_some_and(|until| Instant::now() < until)
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.was_visible = visible;
        if visible {
            let token = self.auth.token();
            self.notifications.start_if_needed(token.as_deref());
            self.support_center.poll(ctx, token.as_deref());
        }
        if visible && self.tab == Tab::Donate {
            self.donate.start_if_needed();
        }
        self.donate.poll(ctx);
        // Пока окно в трее, не строим интерфейс.
        if visible {
            let sidebar = ctx.screen_rect().width() >= 1080.0;
            if sidebar {
                egui::SidePanel::left("primary_navigation")
                    .exact_width(202.0)
                    .resizable(false)
                    .frame(
                        egui::Frame::none()
                            .fill(pal().card)
                            .inner_margin(egui::Margin::symmetric(16.0, 20.0)),
                    )
                    .show(ctx, |ui| {
                        if self.new_year_visuals_active() {
                            winter_ui::paint_background_snow(
                                ui.painter(),
                                ui.max_rect(),
                                ui.input(|input| input.time) as f32,
                                1.3,
                            );
                        }
                        self.ui_navigation(ui);
                    });
            }
            let page_margin = if sidebar { 22.0 } else { 16.0 };
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(pal().bg)
                        .inner_margin(egui::Margin::symmetric(page_margin, page_margin)),
                )
                .show(ctx, |ui| {
                    if self.new_year_visuals_active() {
                        winter_ui::paint_background_snow(
                            ui.painter(),
                            ui.max_rect(),
                            ui.input(|input| input.time) as f32,
                            2.6,
                        );
                    }
                    self.ui_window_titlebar(ui);
                    egui::ScrollArea::vertical()
                        .id_salt("main_content_scroll")
                        .show(ui, |ui| {
                            let inset = ((ui.available_width() - 1780.0) * 0.5).max(0.0);
                            egui::Frame::none()
                                .inner_margin(egui::Margin {
                                    left: inset,
                                    right: inset,
                                    top: 0.0,
                                    bottom: 0.0,
                                })
                                .show(ui, |ui| {
                                    if sidebar {
                                        self.ui_header(ui, false);
                                        if cfg!(windows) {
                                            self.ui_update_banner(ui);
                                        }
                                        self.ui_page(ui);
                                    } else {
                                        self.ui(ui);
                                    }
                                });
                        });
                });
            self.paint_new_year_overlay(ctx);
            self.paint_window_motion(ctx);
            if custom_titlebar_enabled(self.cfg.native_window_frame) {
                window_resize_edges(ctx);
            }
        }
        // Изменения сравниваются с копией, сохранённой после прошлого изменения (а не с клоном на каждый кадр).
        // Так замечаются и правки до построения интерфейса: перетащенные файлы, назначение бинда.
        if self.cfg != self.cfg_prev {
            if self.cfg.running != self.cfg_prev.running || self.cfg.apps != self.cfg_prev.apps {
                self.telemetry.record_feature("mixer");
            }
            if self.cfg.mics != self.cfg_prev.mics {
                self.telemetry.record_feature("microphone");
                if self
                    .cfg
                    .mics
                    .iter()
                    .zip(&self.cfg_prev.mics)
                    .any(|(now, before)| {
                        now.denoise_on != before.denoise_on
                            || now.hpf_on != before.hpf_on
                            || now.eq_on != before.eq_on
                            || now.gate_on != before.gate_on
                    })
                {
                    self.telemetry.record_feature("noise_filter");
                }
            }
            if self.cfg.voices != self.cfg_prev.voices
                || self.cfg.voice_enabled != self.cfg_prev.voice_enabled
                || self.cfg.voice_active != self.cfg_prev.voice_active
            {
                self.telemetry.record_feature("voice_effects");
            }
            if self.cfg.sounds != self.cfg_prev.sounds {
                self.telemetry.record_feature("soundpad");
            }
            if self.cfg.binds != self.cfg_prev.binds {
                self.telemetry.record_feature("hotkeys");
                let before = self
                    .cfg_prev
                    .binds
                    .iter()
                    .filter(|bind| !bind.key.trim().is_empty())
                    .count();
                let after = self
                    .cfg
                    .binds
                    .iter()
                    .filter(|bind| !bind.key.trim().is_empty())
                    .count();
                if after > before {
                    self.telemetry
                        .record_counter("hotkey_bindings_set", (after - before) as u64);
                }
            }
            if self.cfg.ai_model_presets.len() > self.cfg_prev.ai_model_presets.len() {
                self.telemetry.record_counter(
                    "ai_presets_created",
                    (self.cfg.ai_model_presets.len() - self.cfg_prev.ai_model_presets.len()) as u64,
                );
            }
            if self.cfg.monitor_on != self.cfg_prev.monitor_on {
                self.telemetry.record_feature("monitoring");
            }
            if self.cfg.update_check != self.cfg_prev.update_check
                || self.cfg.update_mode != self.cfg_prev.update_mode
            {
                self.telemetry.record_feature("updates");
            }
            self.save_at = Some(Instant::now() + Duration::from_millis(500));
            let _ = self.tx.send(self.cfg.clone());
            *self.shared_cfg.lock().unwrap() = self.cfg.clone();
            if self.cfg.theme != self.cfg_prev.theme {
                self.telemetry.record_counter("theme_switches", 1);
                self.refresh_effective_theme(ctx, true);
            }
            if self.cfg.interface_font != self.cfg_prev.interface_font {
                self.telemetry.record_counter("font_switches", 1);
                fonts::apply(ctx, &self.cfg.interface_font);
            }
            if self.cfg.native_window_frame != self.cfg_prev.native_window_frame {
                ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(
                    self.cfg.native_window_frame,
                ));
            }
            if self.cfg.sounds != self.cfg_prev.sounds {
                let paths: Vec<String> = self.cfg.sounds.iter().map(|s| s.path.clone()).collect();
                self.shared.pad.retain_paths(&paths);
            }
            // горячие клавиши перерегистрируем, только если изменились сами бинды
            let sig = signature(&self.cfg);
            if sig != self.hk_sig {
                self.hk_sig = sig;
                self.hk_dirty = true;
            }
            self.cfg_prev = self.cfg.clone();
        }

        // пока назначаем бинд, все горячие клавиши сняты, чтобы можно было нажать и уже занятое сочетание
        let capturing = self.capture.is_some();
        if self.hk_dirty || capturing != self.hk_paused {
            self.hk_dirty = false;
            self.hk_paused = capturing;
            self.sync_hotkeys(capturing);
        }

        if self.save_at.map_or(false, |t| Instant::now() >= t) {
            self.flush_cfg();
        }

        // Частота перерисовки: быстро только когда окно открыто и есть что анимировать.
        let playing = self.shared.pad.playing() > 0;
        let ms = if !visible {
            1500
        } else if self.tab == Tab::Mixer
            || self.tab == Tab::Donate
            || self.capture.is_some()
            || playing
            || (self.tab == Tab::Recap
                && matches!(
                    self.star_check.state(),
                    github_star::StarCheckState::RequestingDeviceCode
                        | github_star::StarCheckState::AwaitingAuthorization { .. }
                ))
        {
            60
        } else if self.tab == Tab::Recap || self.new_year_visuals_active() {
            80
        } else {
            250
        };
        ctx.request_repaint_after(Duration::from_millis(ms));
    }
}

fn pad_columns(width: f32) -> usize {
    ((width + 8.0) / 172.0).floor().max(1.0) as usize
}

fn voice_effect_columns(width: f32) -> usize {
    if width >= 1180.0 {
        3
    } else if width >= 650.0 {
        2
    } else {
        1
    }
}

fn voice_effects(ui: &mut egui::Ui, voice: &mut config::VoiceCfg) {
    card(ui, "Эффекты", |ui| {
        let width = ui.available_width();
        let count = voice_effect_columns(width);
        let rows = 16_usize.div_ceil(count);
        let spacing = ui.spacing().item_spacing.x;
        let column_width = (width - spacing * (count - 1) as f32) / count as f32;

        ui.columns(count, |columns| {
            for (column_index, column) in columns.iter_mut().enumerate() {
                column.set_width(column_width);
                let mut clip = column.clip_rect();
                clip.set_right(clip.right().min(column.max_rect().right()));
                column.set_clip_rect(clip);
                column.push_id(column_index, |ui| {
                    for row in 0..rows {
                        let effect = row * count + column_index;
                        if effect >= 16 {
                            break;
                        }
                        match effect {
                            0 => slider_row(
                                ui,
                                "Робот, частота (0 — выкл)",
                                &mut voice.robot_hz,
                                0.0..=300.0,
                                " Гц",
                                1.0,
                            ),
                            1 => {
                                pct_row(ui, "Робот, сила", &mut voice.robot_mix, 0.0..=1.0);
                            }
                            2 => slider_row(
                                ui,
                                "Металл, задержка (0 — выкл)",
                                &mut voice.comb_ms,
                                0.0..=20.0,
                                " мс",
                                0.5,
                            ),
                            3 => {
                                pct_row(ui, "Металл, отзвук", &mut voice.comb_fb, 0.0..=0.9);
                            }
                            4 => slider_row(
                                ui,
                                "Огрубление, частота (1 — выкл)",
                                &mut voice.crush_div,
                                1.0..=16.0,
                                " ×",
                                1.0,
                            ),
                            5 => slider_row(
                                ui,
                                "Огрубление, разрядность (16 — выкл)",
                                &mut voice.crush_bits,
                                4.0..=16.0,
                                " бит",
                                1.0,
                            ),
                            6 => slider_row(
                                ui,
                                "Реверберация и хорус",
                                &mut voice.space,
                                0.0..=1.0,
                                "",
                                0.01,
                            ),
                            7 => slider_row(
                                ui,
                                "Цифровые провалы",
                                &mut voice.glitch,
                                0.0..=1.0,
                                "",
                                0.01,
                            ),
                            8 => slider_row(
                                ui,
                                "Срез низов (0 — выкл)",
                                &mut voice.hp_hz,
                                0.0..=1000.0,
                                " Гц",
                                10.0,
                            ),
                            9 => slider_row(
                                ui,
                                "Срез верхов (0 — выкл)",
                                &mut voice.lp_hz,
                                0.0..=12000.0,
                                " Гц",
                                100.0,
                            ),
                            10 => slider_row(
                                ui,
                                "Искажение",
                                &mut voice.drive_db,
                                0.0..=40.0,
                                " дБ",
                                0.5,
                            ),
                            11 => slider_row(
                                ui,
                                "Тремоло, частота",
                                &mut voice.trem_hz,
                                0.0..=60.0,
                                " Гц",
                                0.5,
                            ),
                            12 => {
                                pct_row(ui, "Тремоло, глубина", &mut voice.trem_depth, 0.0..=1.0);
                            }
                            13 => slider_row(
                                ui,
                                "Шум (−90 — выкл)",
                                &mut voice.noise_db,
                                -90.0..=-20.0,
                                " дБ",
                                1.0,
                            ),
                            14 => {
                                visible_checkbox(
                                    ui,
                                    &mut voice.noise_speaking,
                                    "Шум только пока вы говорите",
                                );
                            }
                            15 => {
                                visible_checkbox(
                                    ui,
                                    &mut voice.beeps,
                                    "Сигналы рации в начале и в конце фразы",
                                );
                            }
                            _ => unreachable!(),
                        }
                    }
                });
            }
        });
    });
}

fn responsive_pair(ui: &mut egui::Ui, draw: impl FnMut(&mut egui::Ui, bool)) {
    responsive_pair_with_min(ui, 420.0, draw);
}

fn responsive_pair_with_min(
    ui: &mut egui::Ui,
    min_column: f32,
    mut draw: impl FnMut(&mut egui::Ui, bool),
) {
    let width = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let column = (width - gap).max(0.0) * 0.5;
    if column >= min_column {
        ui.columns(2, |columns| {
            for (index, ui) in columns.iter_mut().enumerate() {
                ui.set_width(column);
                let mut clip = ui.clip_rect();
                clip.set_left(clip.left().max(ui.max_rect().left()));
                clip.set_right(clip.right().min(ui.max_rect().right()));
                ui.set_clip_rect(clip);
                ui.push_id(index == 0, |ui| draw(ui, index == 0));
            }
        });
    } else {
        for left in [true, false] {
            ui.push_id(left, |ui| draw(ui, left));
        }
    }
}

fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none()
        .fill(pal().card)
        .rounding(10.0)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .inner_margin(egui::Margin {
            left: 18.0,
            right: 14.0,
            top: 14.0,
            bottom: 14.0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .size(16.0)
                    .strong()
                    .color(pal().accent_light),
            );
            ui.add_space(9.0);
            add(ui);
        });
    ui.add_space(10.0);
}

fn vad_bar(ui: &mut egui::Ui, v: f32, thr: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(20.0), 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, pal().border);
    let mut fill = rect;
    fill.set_width(rect.width() * v.clamp(0.0, 1.0));
    p.rect_filled(fill, 4.0, if v >= thr { GREEN } else { pal().dim });
    let x = rect.left() + rect.width() * thr.clamp(0.0, 1.0);
    p.line_segment(
        [
            egui::pos2(x, rect.top() - 2.0),
            egui::pos2(x, rect.bottom() + 2.0),
        ],
        Stroke::new(2.0_f32, YELLOW),
    );
}

fn meter(ui: &mut egui::Ui, level: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(20.0), 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, pal().border);
    let l = level.clamp(0.0, 1.0).sqrt();
    let mut fill = rect;
    fill.set_width(rect.width() * l);
    let col = if l > 0.9 {
        RED
    } else if l > 0.7 {
        YELLOW
    } else {
        GREEN
    };
    p.rect_filled(fill, 4.0, col);
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const SCALE_NAMES: [&str; 3] = ["Хроматическая", "Мажор", "Минор"];

/// Строка с ползунком: подпись, значение, единицы.
fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
    step: f64,
) {
    fitted_slider(
        ui,
        label,
        egui::Slider::new(v, range)
            .suffix(suffix)
            .step_by(step)
            .max_decimals(1),
    );
}

fn fitted_slider(ui: &mut egui::Ui, label: &str, slider: egui::Slider<'_>) {
    ui.label(label);
    ui.scope(|ui| {
        // Slider's value editor accepts direct numeric input, including 300% and 500% ranges.
        let width = ui.available_width();
        ui.spacing_mut().slider_width = (width - 110.0).clamp(32.0, 320.0);
        ui.add(slider.show_value(true).trailing_fill(true));
    });
}

fn percent_editor(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let mut percent = f64::from(*value) * 100.0;
    let response = ui
        .add(
            egui::DragValue::new(&mut percent)
                .range(f64::from(*range.start()) * 100.0..=f64::from(*range.end()) * 100.0)
                .suffix("%")
                .speed(1.0)
                .max_decimals(1)
                .update_while_editing(false),
        )
        .on_hover_text("Нажмите на число, чтобы ввести процент с клавиатуры");
    if response.changed() {
        *value = (percent / 100.0) as f32;
    }
    response.changed()
}

fn console_strip(
    ui: &mut egui::Ui,
    title: &str,
    gain: Option<(&mut f32, f32)>,
    level: Option<f32>,
) {
    if !title.is_empty() {
        ui.label(RichText::new(title).strong());
    }
    const SCALE_HEIGHT: f32 = 104.0;
    let mut gain = gain;
    ui.horizontal_top(|ui| {
        if let Some((value, max)) = gain.as_mut() {
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{:.0}%", *max * 100.0)).small());
                ui.spacing_mut().slider_width = SCALE_HEIGHT;
                ui.add(
                    egui::Slider::new(*value, 0.0..=*max)
                        .vertical()
                        .show_value(false),
                );
                ui.label(RichText::new("0%").small());
            });
        }
        if let Some(level) = level {
            ui.vertical(|ui| {
                let (label_space, _) = ui.allocate_exact_size(
                    vec2(16.0, ui.text_style_height(&egui::TextStyle::Small)),
                    Sense::hover(),
                );
                if gain.is_none() {
                    ui.painter().text(
                        label_space.left_center(),
                        egui::Align2::LEFT_CENTER,
                        "Пик",
                        egui::TextStyle::Small.resolve(ui.style()),
                        pal().dim,
                    );
                }
                let (rect, response) =
                    ui.allocate_exact_size(vec2(16.0, SCALE_HEIGHT), Sense::hover());
                let p = pal();
                for segment in 0..16 {
                    let step = SCALE_HEIGHT / 16.0;
                    let y = rect.bottom() - (segment + 1) as f32 * step;
                    let r = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), y),
                        vec2(16.0, step - 2.0),
                    );
                    let lit = level.clamp(0.0, 1.0).sqrt() * 16.0 > segment as f32;
                    ui.painter()
                        .rect_filled(r, 1.5, if lit { SIGNAL } else { p.border });
                }
                response.on_hover_text("Уровень сигнала");
                ui.allocate_exact_size(
                    vec2(16.0, ui.text_style_height(&egui::TextStyle::Small)),
                    Sense::hover(),
                );
            });
        }
    });
    if let Some((value, max)) = gain {
        percent_editor(ui, value, 0.0..=max);
    } else {
        ui.label(RichText::new("Виртуальный выход").small().color(pal().dim));
    }
}

/// Ползунок и отдельное поле точного ввода процентов.
fn pct_row(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    ui.label(label);
    percent_control(ui, v, range, label)
}

fn percent_control(
    ui: &mut egui::Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 104.0).clamp(32.0, 280.0);
        let changed = ui
            .add(
                egui::Slider::new(v, range.clone())
                    .show_value(false)
                    .trailing_fill(true),
            )
            .on_hover_text(label)
            .changed();
        percent_editor(ui, v, range) || changed
    })
    .inner
}

/// Маленький цветной кружок статуса.
fn dot(ui: &mut egui::Ui, color: Color32, filled: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    if filled {
        ui.painter().circle_filled(r.center(), 4.0, color);
    } else {
        ui.painter()
            .circle_stroke(r.center(), 3.5, Stroke::new(1.3_f32, color));
    }
}

fn sliders(ui: &mut egui::Ui, volume: &mut f32, delay: &mut f32) {
    pct_row(ui, "Громкость", volume, 0.0..=5.0);
    slider_row(ui, "Задержка", delay, 0.0..=300.0, " мс", 1.0);
}

// Иконки рисуются вручную: в шрифте egui нет стрелок и крестика (получались квадраты).
#[derive(Clone, Copy)]
enum Ic {
    Up,
    Down,
    Close,
}

fn notification_bell_button(ui: &mut egui::Ui, unread: usize, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(92.0, 36.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(
        response.id,
        response.hovered() || active,
        ui.style().animation_time,
    );
    let fill = donate::mix(pal().card, pal().accent, hover * 0.30);
    let edge = donate::mix(pal().border, pal().accent_light, hover);
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, fill);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, edge));

    let center = rect.left_center() + vec2(17.0, -1.0);
    let bell = [
        (-5.0, 3.0),
        (-4.6, 0.0),
        (-3.8, -4.0),
        (-1.5, -6.4),
        (0.0, -6.8),
        (1.5, -6.4),
        (3.8, -4.0),
        (4.6, 0.0),
        (5.0, 3.0),
        (7.0, 5.0),
        (7.0, 6.0),
        (-7.0, 6.0),
        (-7.0, 5.0),
        (-5.0, 3.0),
    ];
    for pair in bell.windows(2) {
        painter.line_segment(
            [
                center + vec2(pair[0].0, pair[0].1),
                center + vec2(pair[1].0, pair[1].1),
            ],
            Stroke::new(1.5_f32, pal().accent_light),
        );
    }
    painter.circle_filled(center + vec2(0.0, 7.5), 1.3, pal().accent_light);
    painter.text(
        rect.left_center() + vec2(31.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "Новости",
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
    if unread > 0 {
        let badge = rect.right_top() + vec2(-5.0, 5.0);
        painter.circle_filled(badge, 8.0, Color32::from_rgb(239, 78, 91));
        painter.text(
            badge,
            egui::Align2::CENTER_CENTER,
            if unread > 99 {
                "99+".to_owned()
            } else {
                unread.to_string()
            },
            egui::FontId::proportional(9.0),
            Color32::WHITE,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if unread == 0 {
            "Открыть новости проекта"
        } else {
            "Есть непрочитанные сообщения"
        })
}

fn nav_icon(p: &egui::Painter, c: egui::Pos2, tab: Tab, color: Color32) {
    let stroke = Stroke::new(1.6_f32, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([c + vec2(a.0, a.1), c + vec2(b.0, b.1)], stroke);
    };
    match tab {
        Tab::Mixer => {
            for (x, y) in [(-5.0, 2.0), (0.0, -3.0), (5.0, 0.0)] {
                line((x, -7.0), (x, 7.0));
                p.circle_filled(c + vec2(x, y), 2.3, color);
            }
        }
        Tab::Mic => {
            p.rect_stroke(
                egui::Rect::from_center_size(c - vec2(0.0, 2.0), vec2(6.0, 10.0)),
                3.0,
                stroke,
            );
            line((-5.0, 1.0), (0.0, 5.0));
            line((5.0, 1.0), (0.0, 5.0));
            line((0.0, 5.0), (0.0, 8.0));
        }
        Tab::Voices => {
            for (x, h) in [(-6.0, 2.0), (-3.0, 5.0), (0.0, 7.0), (3.0, 4.0), (6.0, 2.0)] {
                line((x, -h), (x, h));
            }
        }
        Tab::Pad => {
            for x in [-4.0, 4.0] {
                for y in [-4.0, 4.0] {
                    p.rect_stroke(
                        egui::Rect::from_center_size(c + vec2(x, y), vec2(5.0, 5.0)),
                        1.0,
                        stroke,
                    );
                }
            }
        }
        Tab::Binds => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(15.0, 11.0)),
                2.0,
                stroke,
            );
            for x in [-4.0, 0.0, 4.0] {
                p.circle_filled(c + vec2(x, -2.0), 0.9, color);
            }
            line((-4.0, 2.0), (4.0, 2.0));
        }
        Tab::Settings => {
            p.circle_stroke(c, 5.0, stroke);
            p.circle_stroke(c, 1.6, stroke);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (x, y) = (a.cos(), a.sin());
                line((x * 5.0, y * 5.0), (x * 7.5, y * 7.5));
            }
        }
        Tab::Recap => {
            p.circle_stroke(c, 7.0, stroke);
            line((-4.0, 3.0), (-1.0, -1.0));
            line((-1.0, -1.0), (2.0, 1.0));
            line((2.0, 1.0), (5.0, -4.0));
        }
        Tab::Donate => {}
        Tab::News => {
            p.circle_stroke(c, 6.0, stroke);
            line((-4.0, 3.0), (-3.0, -1.0));
            line((-3.0, -1.0), (-1.0, -4.0));
            line((-1.0, -4.0), (1.0, -4.0));
            line((1.0, -4.0), (3.0, -1.0));
            line((3.0, -1.0), (4.0, 3.0));
            line((-5.0, 4.0), (5.0, 4.0));
        }
        Tab::Support => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, vec2(14.0, 10.0)),
                3.0,
                stroke,
            );
            line((-4.0, 5.0), (-6.0, 8.0));
            line((-6.0, 8.0), (-1.0, 5.0));
            for x in [-3.0, 0.0, 3.0] {
                p.circle_filled(c + vec2(x, 0.0), 0.8, color);
            }
        }
    }
}

fn mute_button(ui: &mut egui::Ui, muted: bool, mic: bool) -> bool {
    let label = if muted {
        "    Включить"
    } else {
        "    Заглушить"
    };
    let fill = if muted {
        RED.linear_multiply(0.30)
    } else {
        pal().card
    };
    let response = ui.add(
        egui::Button::new(label)
            .fill(fill)
            .min_size(vec2(120.0, 34.0)),
    );
    let c = response.rect.left_center() + vec2(19.0, 0.0);
    let color = if muted { RED } else { pal().accent_light };
    let p = ui.painter();
    if mic {
        nav_icon(p, c, Tab::Mic, color);
    } else {
        p.add(egui::Shape::convex_polygon(
            [
                (-7.0, -3.0),
                (-3.0, -3.0),
                (2.0, -7.0),
                (2.0, 7.0),
                (-3.0, 3.0),
                (-7.0, 3.0),
            ]
            .into_iter()
            .map(|(x, y)| c + vec2(x, y))
            .collect(),
            color,
            Stroke::NONE,
        ));
        if !muted {
            p.line_segment(
                [c + vec2(5.0, -4.0), c + vec2(7.0, 0.0)],
                Stroke::new(1.5_f32, color),
            );
            p.line_segment(
                [c + vec2(7.0, 0.0), c + vec2(5.0, 4.0)],
                Stroke::new(1.5_f32, color),
            );
        }
    }
    if muted {
        p.line_segment(
            [c + vec2(-8.0, 8.0), c + vec2(8.0, -8.0)],
            Stroke::new(2.0_f32, color),
        );
    }
    response.clicked()
}

fn icon_btn(ui: &mut egui::Ui, ic: Ic) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 22.0), Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id, resp.hovered(), ui.style().animation_time);
    let bg = donate::mix(pal().card, pal().accent, hover * 0.24);
    let p = ui.painter();
    p.rect_filled(rect, 6.0, bg);
    p.rect_stroke(
        rect,
        6.0,
        Stroke::new(1.2 + hover * 0.6, pal().accent_light),
    );
    let c = rect.center();
    let col = if matches!(ic, Ic::Close) {
        donate::mix(pal().dim, RED, hover)
    } else {
        donate::mix(pal().dim, Color32::WHITE, hover)
    };
    let st = Stroke::new(1.6_f32, col);
    match ic {
        Ic::Up => {
            p.line_segment([c + vec2(-4.5, 2.0), c + vec2(0.0, -2.5)], st);
            p.line_segment([c + vec2(0.0, -2.5), c + vec2(4.5, 2.0)], st);
        }
        Ic::Down => {
            p.line_segment([c + vec2(-4.5, -2.0), c + vec2(0.0, 2.5)], st);
            p.line_segment([c + vec2(0.0, 2.5), c + vec2(4.5, -2.0)], st);
        }
        Ic::Close => {
            p.line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], st);
            p.line_segment([c + vec2(-3.5, 3.5), c + vec2(3.5, -3.5)], st);
        }
    }
    let label = match ic {
        Ic::Up => "Переместить выше",
        Ic::Down => "Переместить ниже",
        Ic::Close => "Удалить",
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn clickable_image(ui: &mut egui::Ui, image: egui::Image, label: &'static str) -> egui::Response {
    let response = ui.add(image.sense(Sense::click()));
    let hover =
        ui.ctx()
            .animate_bool_with_time(response.id, response.hovered(), ui.style().animation_time);
    ui.painter().rect_stroke(
        response.rect,
        5.0,
        Stroke::new(1.2 + hover * 0.6, pal().accent_light),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn status_dot(ui: &mut egui::Ui, color: Color32, text: &str, filled: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        if filled {
            ui.painter().circle_filled(r.center(), 4.0, color);
        } else {
            ui.painter()
                .circle_stroke(r.center(), 3.5, Stroke::new(1.3_f32, color));
        }
        ui.label(RichText::new(text).color(color));
    });
}

fn add_app(cfg: &mut Config, label: &str, exe: &str) {
    let mut exe = exe.trim().to_string();
    if !exe.to_lowercase().ends_with(".exe") {
        exe.push_str(".exe");
    }
    if cfg.apps.iter().any(|a| a.exe.eq_ignore_ascii_case(&exe)) {
        return;
    }
    cfg.apps.push(AppCfg {
        label: label.trim().to_string(),
        exe,
        ..Default::default()
    });
}

fn visible_checkbox(
    ui: &mut egui::Ui,
    checked: &mut bool,
    label: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.scope(|ui| {
        let label = label.into().strong();
        let p = pal();
        ui.spacing_mut().icon_width = 18.0;
        ui.spacing_mut().icon_spacing = 8.0;
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.bg_fill = p.bg;
        widgets.inactive.bg_stroke = Stroke::new(1.5_f32, p.accent_light);
        widgets.inactive.fg_stroke = Stroke::new(2.0_f32, Color32::WHITE);
        widgets.inactive.rounding = Rounding::same(5.0);
        widgets.hovered.bg_fill = donate::mix(p.bg, p.accent, 0.22);
        widgets.hovered.bg_stroke = Stroke::new(1.9_f32, p.accent_light);
        widgets.hovered.fg_stroke = Stroke::new(2.0_f32, Color32::WHITE);
        widgets.hovered.rounding = Rounding::same(5.0);
        widgets.active.bg_fill = p.accent;
        widgets.active.bg_stroke = Stroke::new(1.6_f32, p.accent_light);
        widgets.active.fg_stroke = Stroke::new(2.0_f32, Color32::WHITE);
        widgets.active.rounding = Rounding::same(5.0);
        widgets.noninteractive.bg_fill = p.bg;
        widgets.noninteractive.bg_stroke = Stroke::new(1.2_f32, p.dim);
        widgets.noninteractive.fg_stroke = Stroke::new(1.8_f32, p.dim);
        widgets.noninteractive.rounding = Rounding::same(5.0);
        ui.checkbox(checked, label)
    })
    .inner
}

fn apply_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = pal().bg;
    v.window_fill = pal().card;
    v.extreme_bg_color = pal().bg;
    v.hyperlink_color = pal().accent_light;
    v.selection.bg_fill = pal().accent;
    let base = pal().card;
    let hover = donate::mix(base, pal().accent, 0.26);
    v.widgets.inactive.bg_fill = base;
    v.widgets.inactive.bg_stroke = Stroke::new(1.25_f32, pal().accent_light);
    v.widgets.inactive.fg_stroke = Stroke::new(1.6_f32, pal().accent_light);
    v.slider_trailing_fill = true;
    v.widgets.inactive.weak_bg_fill = base;
    v.widgets.hovered.bg_fill = hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.9_f32, pal().accent_light);
    v.widgets.hovered.fg_stroke = Stroke::new(1.9_f32, Color32::WHITE);
    v.widgets.hovered.weak_bg_fill = hover;
    v.widgets.active.bg_fill = pal().accent;
    v.widgets.active.bg_stroke = Stroke::new(2.0_f32, pal().accent_light);
    v.widgets.active.fg_stroke = Stroke::new(2.0_f32, Color32::WHITE);
    v.widgets.active.weak_bg_fill = pal().accent;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
    ] {
        w.rounding = Rounding::same(7.0);
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.animation_time = 0.18;
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        s.spacing.item_spacing = vec2(12.0, 10.0);
        s.spacing.slider_width = 136.0;
        s.spacing.slider_rail_height = 6.0;
        s.spacing.interact_size.y = 30.0;
        s.spacing.button_padding = vec2(13.0, 7.0);
        for (role, size) in [
            (egui::TextStyle::Body, 16.0),
            (egui::TextStyle::Button, 16.0),
            (egui::TextStyle::Small, 13.0),
        ] {
            s.text_styles.insert(role, egui::FontId::proportional(size));
        }
    });
}

// ───────────────────────────── Трей ─────────────────────────────

/// Окно видно на экране (не в трее и не свёрнуто). Когда нет, интерфейс не рисуется.
static VISIBLE: AtomicBool = AtomicBool::new(true);
static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Пользователь выбрал «Выход»: закрытие окна больше не сворачивает в трей.
static QUIT: AtomicBool = AtomicBool::new(false);
/// Актуальный конфиг для сохранения при выходе.
static SHARED_CFG: std::sync::OnceLock<Arc<Mutex<Config>>> = std::sync::OnceLock::new();

/// Попросить окно закрыться штатно (WM_CLOSE), чтобы корректно сработали деструкторы:
/// иконка в трее убирается, конфиг сохраняется. Если окно скрыто и кадры не идут, через 2,5 с выход принудительный.
fn request_quit(ctx: &egui::Context) {
    QUIT.store(true, Ordering::Relaxed);
    if let Some(c) = SHARED_CFG.get() {
        c.lock().unwrap().save();
    }
    post_close_to_window();
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    ctx.request_repaint();
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(2500));
        std::process::exit(0);
    });
}

#[cfg(windows)]
#[repr(C)]
struct ProcMemCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_nonpaged: usize,
    quota_nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32EmptyWorkingSet(process: isize) -> i32;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut ProcMemCounters, cb: u32) -> i32;
    fn CreateMutexW(attrs: *const std::ffi::c_void, initial_owner: i32, name: *const u16) -> isize;
    fn CreateEventW(
        attrs: *const std::ffi::c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> isize;
    fn SetEvent(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn GetLastError() -> u32;
    fn GetCurrentProcessId() -> u32;
    fn CloseHandle(handle: isize) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowTextW(hwnd: isize, buf: *mut u16, max_count: i32) -> i32;
    fn ShowWindowAsync(hwnd: isize, cmd: i32) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
}

#[cfg(windows)]
extern "system" fn find_window_cb(hwnd: isize, lparam: isize) -> i32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            let mut buf = [0u16; 64];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), 64);
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "Voice Mixer" {
                *(lparam as *mut isize) = hwnd;
                return 0; // нашли, перебор окон можно остановить
            }
        }
    }
    1
}

/// Окно программы средствами Windows (0 — не найдено).
#[cfg(windows)]
fn find_own_window() -> isize {
    let mut found: isize = 0;
    unsafe {
        EnumWindows(find_window_cb, &mut found as *mut isize as isize);
    }
    found
}

/// Показать и вывести на передний план окно напрямую через Windows.
/// Команды egui применяются только во время кадра, а скрытое окно кадры может не получать,
/// поэтому без этого окно из трея иногда не возвращалось.
#[cfg(windows)]
fn native_show_window() {
    let h = find_own_window();
    if h == 0 {
        return;
    }
    unsafe {
        // Сигнал может прийти не из GUI-потока. Не блокируем его на оконной процедуре.
        let cmd = if IsIconic(h) != 0 { 9 } else { 5 }; // SW_RESTORE / SW_SHOW
        ShowWindowAsync(h, cmd);
    }
}

#[cfg(not(windows))]
fn native_show_window() {}

#[cfg(windows)]
fn post_close_to_window() {
    let h = find_own_window();
    if h != 0 {
        unsafe {
            PostMessageW(h, 0x0010, 0, 0); // WM_CLOSE
        }
    }
}

#[cfg(not(windows))]
fn post_close_to_window() {}

// ───────────────────────────── Один экземпляр программы

#[cfg(windows)]
static INSTANCE_MUTEX: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static SHOW_EVENT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// true — это первая копия, можно продолжать запуск.
/// false — копия уже запущена: ей отправлен сигнал показать окно (если запуск не автозапуском в трей).
/// `wait` — перезапуск после обновления: ждём до 15 с, пока закроется прежняя копия.
fn retry_single_instance(
    wait: bool,
    mut attempt: impl FnMut() -> bool,
    mut pause: impl FnMut(Duration),
) -> bool {
    let attempts = if wait { 60 } else { 1 };
    for n in 0..attempts {
        if attempt() {
            return true;
        }
        if n + 1 < attempts {
            pause(Duration::from_millis(250));
        }
    }
    false
}

#[cfg(windows)]
fn acquire_single_instance(quiet: bool, wait: bool) -> bool {
    retry_single_instance(
        wait,
        || unsafe {
            let m = CreateMutexW(
                std::ptr::null(),
                0,
                wide("Local\\VoiceMixer.SingleInstance").as_ptr(),
            );
            let already = m != 0 && GetLastError() == 183; // ERROR_ALREADY_EXISTS
            if !already {
                let ev = CreateEventW(
                    std::ptr::null(),
                    0,
                    0,
                    wide("Local\\VoiceMixer.ShowWindow").as_ptr(),
                );
                // дескрипторы живут до конца процесса: пока он работает, вторая копия не запустится
                INSTANCE_MUTEX.store(m, Ordering::Relaxed);
                SHOW_EVENT.store(ev, Ordering::Relaxed);
                return true;
            }
            if m != 0 {
                CloseHandle(m); // иначе объект не исчезнет, даже когда прежняя копия закроется
            }
            if !wait && !quiet {
                let ev = CreateEventW(
                    std::ptr::null(),
                    0,
                    0,
                    wide("Local\\VoiceMixer.ShowWindow").as_ptr(),
                );
                if ev != 0 {
                    SetEvent(ev);
                    CloseHandle(ev);
                }
            }
            false
        },
        std::thread::sleep,
    )
}

#[cfg(target_os = "linux")]
static INSTANCE_LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
fn acquire_single_instance(_quiet: bool, wait: bool) -> bool {
    use fs2::FileExt;
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;

    let uid = std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_else(|| std::env::var("USER").unwrap_or_else(|_| "user".into()));
    let path = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("voice-mixer-{uid}.lock"));
    retry_single_instance(
        wait,
        || {
            let Ok(file) = OpenOptions::new()
                .create(true)
                .write(true)
                .mode(0o600)
                .open(&path)
            else {
                return false;
            };
            if file.try_lock_exclusive().is_err() {
                return false;
            }
            INSTANCE_LOCK.set(file).is_ok()
        },
        std::thread::sleep,
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
fn acquire_single_instance(_quiet: bool, _wait: bool) -> bool {
    true
}

/// Ждёт сигнала от второй копии и показывает окно этой.
#[cfg(windows)]
fn start_show_listener(ctx: egui::Context) {
    let ev = SHOW_EVENT.load(Ordering::Relaxed);
    if ev == 0 {
        return;
    }
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || loop {
            if unsafe { WaitForSingleObject(ev, 0xFFFF_FFFF) } != 0 {
                break;
            }
            show_window(&ctx);
        })
        .ok();
}

#[cfg(not(windows))]
fn start_show_listener(_ctx: egui::Context) {}

/// Вернуть системе неиспользуемые страницы памяти (в диспетчере задач потребление заметно падает).
#[cfg(windows)]
fn trim_memory() {
    unsafe {
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// (рабочий набор, приватная память) процесса в МБ.
#[cfg(windows)]
fn proc_mem_mb() -> (usize, usize) {
    unsafe {
        let mut c = ProcMemCounters {
            cb: std::mem::size_of::<ProcMemCounters>() as u32,
            page_fault_count: 0,
            peak_working_set: 0,
            working_set: 0,
            quota_peak_paged: 0,
            quota_paged: 0,
            quota_peak_nonpaged: 0,
            quota_nonpaged: 0,
            pagefile: 0,
            peak_pagefile: 0,
        };
        let cb = c.cb;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, cb) != 0 {
            (c.working_set / 1_048_576, c.pagefile / 1_048_576)
        } else {
            (0, 0)
        }
    }
}

#[cfg(not(windows))]
fn trim_memory() {}

#[cfg(target_os = "linux")]
fn proc_mem_mb() -> (usize, usize) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (0, 0);
    };
    let value_kb = |key: &str| -> usize {
        status
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                (name == key).then(|| value.split_whitespace().next()?.parse::<usize>().ok())?
            })
            .unwrap_or(0)
    };
    let resident = value_kb("VmRSS") / 1024;
    let private = (value_kb("VmData") + value_kb("VmSwap")) / 1024;
    (resident, private)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn proc_mem_mb() -> (usize, usize) {
    (0, 0)
}

fn show_window(ctx: &egui::Context) {
    if SHOW_REQUESTED.swap(true, Ordering::AcqRel) {
        return;
    }
    ctx.request_repaint();
    // Скрытый HWND иногда не получает кадр. Win32 — запасной путь,
    // только если GUI-поток ещё не обработал запрос на показ.
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        if (SHOW_REQUESTED.load(Ordering::Acquire) || VISIBLE.load(Ordering::Relaxed))
            && !QUIT.load(Ordering::Relaxed)
        {
            native_show_window();
            ctx.request_repaint();
        }
    });
}

fn make_tray(ctx: &egui::Context) -> Option<TrayIcon> {
    #[cfg(target_os = "linux")]
    if let Err(error) = gtk::init() {
        eprintln!("Не удалось инициализировать GTK для значка в трее: {error}");
        return None;
    }

    let menu = Menu::new();
    let show = MenuItem::new("Показать", true, None);
    let quit = MenuItem::new("Выход", true, None);
    menu.append_items(&[&show, &quit]).ok()?;
    let show_id = show.id().clone();
    let quit_id = quit.id().clone();

    let c = ctx.clone();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == show_id {
            show_window(&c);
        } else if e.id == quit_id {
            request_quit(&c);
        }
    }));
    let c2 = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = e
        {
            show_window(&c2);
        }
    }));

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Voice Mixer")
        .with_icon(make_icon())
        .build()
        .ok()
}

fn make_icon() -> Icon {
    Icon::from_rgba(icon_rgba(32), 32, 32).expect("icon")
}

/// Иконка: фиолетовый круг с тремя белыми «столбиками» уровня. Рисуется в любом размере (сглаживание 3×3).
fn icon_rgba(n: usize) -> Vec<u8> {
    let bars: [(f32, f32, f32); 3] = [(9.5, 13.5, 7.0), (14.5, 18.5, 11.0), (19.5, 23.5, 5.0)];
    let k = 32.0 / n as f32;
    let mut out = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (mut r, mut g, mut b, mut cov) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..3 {
                for sx in 0..3 {
                    let fx = (x as f32 + (sx as f32 + 0.5) / 3.0) * k;
                    let fy = (y as f32 + (sy as f32 + 0.5) / 3.0) * k;
                    let (dx, dy) = (fx - 16.0, fy - 16.0);
                    if (dx * dx + dy * dy).sqrt() < 14.5 {
                        let in_bar = bars
                            .iter()
                            .any(|(a, c, h)| fx >= *a && fx < *c && dy.abs() < *h);
                        let col = if in_bar {
                            [255.0, 255.0, 255.0]
                        } else {
                            [124.0, 92.0, 255.0]
                        };
                        r += col[0];
                        g += col[1];
                        b += col[2];
                        cov += 1.0;
                    }
                }
            }
            if cov > 0.0 {
                out.extend_from_slice(&[
                    (r / cov) as u8,
                    (g / cov) as u8,
                    (b / cov) as u8,
                    (cov / 9.0 * 255.0) as u8,
                ]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    out
}

// ───────────────────────────── Автозапуск ─────────────────────────────

fn tray_launch_arg(arg: &std::ffi::OsStr) -> bool {
    arg == "--autostart" || arg == "--minimized"
}

/// Возвращает только прежнюю запись, принадлежащую этому экземпляру программы.
#[cfg(windows)]
fn legacy_autostart(exe: &std::path::Path) -> std::io::Result<Option<RegKey>> {
    use std::io::ErrorKind::NotFound;
    let key = match RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN_KEY) {
        Ok(key) => key,
        Err(error) if error.kind() == NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match key.get_value::<String, _>("VoiceMixer") {
        Ok(value) if is_legacy_autostart(&value, exe) => Ok(Some(key)),
        Ok(_) => Ok(None),
        Err(error)
            if error.kind() == NotFound || error.kind() == std::io::ErrorKind::InvalidData =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn remove_legacy_autostart(exe: &std::path::Path) -> std::io::Result<()> {
    use winreg::enums::{KEY_QUERY_VALUE, KEY_SET_VALUE};
    if legacy_autostart(exe)?.is_none() {
        return Ok(());
    }
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let value: String = key.get_value("VoiceMixer")?;
    if is_legacy_autostart(&value, exe) {
        key.delete_value("VoiceMixer")?;
    }
    Ok(())
}

#[cfg(windows)]
fn migrate_autostart() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    if legacy_autostart(&exe)?.is_some() {
        start_menu::save_startup(&start_menu::startup_path()?, &exe)?;
        remove_legacy_autostart(&exe)?;
    }
    let shortcut = start_menu::startup_path()?;
    if start_menu::startup_belongs(&shortcut)? {
        start_menu::save_startup(&shortcut, &exe)?;
    }
    Ok(())
}

#[cfg(windows)]
fn is_legacy_autostart(value: &str, exe: &std::path::Path) -> bool {
    let value = value.trim();
    let path = exe.to_string_lossy();
    [format!("\"{path}\""), path.into_owned()]
        .iter()
        .any(|form| {
            ["", " --minimized", " --autostart"]
                .iter()
                .any(|arg| value.eq_ignore_ascii_case(&format!("{form}{arg}")))
        })
}

#[cfg(windows)]
fn autostart_enabled() -> std::io::Result<bool> {
    let exe = std::env::current_exe()?;
    if legacy_autostart(&exe)?.is_some() {
        return Ok(true);
    }
    start_menu::startup_owned(&start_menu::startup_path()?, &exe)
}

#[cfg(windows)]
fn set_autostart(on: bool) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let shortcut = start_menu::startup_path()?;
    if on {
        start_menu::save_startup(&shortcut, &exe)?;
        remove_legacy_autostart(&exe)?;
    } else {
        remove_legacy_autostart(&exe)?;
        if start_menu::startup_belongs(&shortcut)? {
            std::fs::remove_file(shortcut)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn autostart_path() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("autostart")
        .join("voice-mixer.desktop")
}

#[cfg(target_os = "linux")]
fn desktop_entry(exe: &std::path::Path) -> String {
    let path = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    format!(
        "[Desktop Entry]\nType=Application\nName=Voice Mixer\nComment=Voice Mixer audio mixer\nExec=\"{path}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(target_os = "linux")]
fn migrate_autostart() -> std::io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn autostart_enabled() -> std::io::Result<bool> {
    let exe = std::env::current_exe()?;
    let path = autostart_path();
    if !path.is_file() {
        return Ok(false);
    }
    Ok(std::fs::read_to_string(path)? == desktop_entry(&exe))
}

#[cfg(target_os = "linux")]
fn set_autostart(on: bool) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let path = autostart_path();
    let exe = std::env::current_exe()?;
    if on {
        if path.exists() && !autostart_enabled()? {
            return Err(Error::new(
                ErrorKind::AlreadyExists,
                "файл автозапуска voice-mixer.desktop уже занят",
            ));
        }
        std::fs::create_dir_all(path.parent().unwrap_or_else(|| std::path::Path::new(".")))?;
        std::fs::write(path, desktop_entry(&exe))
    } else if autostart_enabled()? {
        std::fs::remove_file(path)
    } else {
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn migrate_autostart() -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn autostart_enabled() -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn set_autostart(_on: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, windows))]
mod startup_tests {
    use super::*;

    #[test]
    fn only_explicit_flags_request_tray_start() {
        for arg in ["--autostart", "--minimized"] {
            assert!(tray_launch_arg(std::ffi::OsStr::new(arg)));
        }
        for arg in ["--after-update", "--minimized=false", "voice-mixer.exe"] {
            assert!(!tray_launch_arg(std::ffi::OsStr::new(arg)));
        }
    }

    #[test]
    fn migrates_legacy_entry_only_for_this_executable() {
        let exe = std::path::Path::new(r"C:\Program Files\Voice Mixer\voice-mixer.exe");
        let quoted = format!("\"{}\"", exe.display());
        assert!(is_legacy_autostart(&quoted, exe));
        assert!(is_legacy_autostart(&format!("{quoted} --minimized"), exe));
        assert!(is_legacy_autostart(&format!("{quoted} --autostart"), exe));
        assert!(!is_legacy_autostart(
            &format!("{quoted} --after-update"),
            exe
        ));
        assert!(!is_legacy_autostart(
            r#""D:\other\voice-mixer.exe" --minimized"#,
            exe
        ));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_startup_tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_executable_paths() {
        let entry = desktop_entry(std::path::Path::new("/opt/Voice Mixer/voice-mixer"));
        assert!(entry.contains("Exec=\"/opt/Voice Mixer/voice-mixer\"\n"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
    }

    #[test]
    fn desktop_entry_escapes_special_characters() {
        let entry = desktop_entry(std::path::Path::new("/opt/Voice\\\"Mixer/voice-mixer"));
        assert!(entry.contains("/opt/Voice\\\\\\\"Mixer/voice-mixer"));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn after_update_waits_for_the_previous_process_to_release_its_lock() {
        let mut attempts = 0;
        let mut waits = 0;
        let acquired = retry_single_instance(
            true,
            || {
                attempts += 1;
                attempts == 3
            },
            |_| waits += 1,
        );
        assert!(acquired);
        assert_eq!(attempts, 3);
        assert_eq!(waits, 2);
    }

    #[test]
    fn regular_launch_does_not_wait_for_a_running_instance() {
        let mut attempts = 0;
        let mut waits = 0;
        let acquired = retry_single_instance(
            false,
            || {
                attempts += 1;
                false
            },
            |_| waits += 1,
        );
        assert!(!acquired);
        assert_eq!(attempts, 1);
        assert_eq!(waits, 0);
    }

    #[test]
    fn all_tabs_fit_at_three_window_widths() {
        for width in [760.0, 1040.0, 1920.0] {
            for tab in [
                Tab::Mixer,
                Tab::Mic,
                Tab::Voices,
                Tab::Pad,
                Tab::Binds,
                Tab::Settings,
                Tab::Recap,
                Tab::Donate,
                Tab::News,
                Tab::Support,
            ] {
                let ctx = egui::Context::default();
                apply_style(&ctx);
                let (tx, _) = std::sync::mpsc::channel();
                let mut app = App::new_ui(Config::default(), tx, Shared::new());
                app.tab = tab;
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 1080.0));
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::none().inner_margin(16.0))
                            .show(ctx, |ui| {
                                let right = ui.max_rect().right();
                                app.ui(ui);
                                assert!(
                                    ui.min_rect().right() <= right + 1.0,
                                    "tab {} at width {width}: content ends at {}, limit {right}",
                                    tab as u8,
                                    ui.min_rect().right()
                                );
                            });
                    },
                );
            }
        }
    }

    #[test]
    fn soundpad_fits_four_clips_in_one_row_at_minimum_window_width() {
        let render = |count| {
            let ctx = egui::Context::default();
            apply_style(&ctx);
            let (tx, _) = std::sync::mpsc::channel();
            let mut app = App::new_ui(Config::default(), tx, Shared::new());
            app.cfg.pad_view = "Плитки".into();
            app.cfg.sounds = (0..count)
                .map(|i| SoundCfg {
                    id: i + 1,
                    name: format!("Клип {i} с очень длинным названием"),
                    path: format!("clip{i}.wav"),
                    group: "Длинное название группы".into(),
                    key: "Ctrl+Alt+Shift+F12".into(),
                    volume: 3.0,
                    ..Default::default()
                })
                .collect();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(760.0, 800.0),
                )),
                ..Default::default()
            };
            let mut height = 0.0;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none().inner_margin(16.0))
                    .show(ctx, |ui| {
                        let top = ui.cursor().top();
                        let right = ui.max_rect().right();
                        app.ui_pad(ui);
                        assert!(ui.min_rect().right() <= right + 1.0);
                        height = ui.min_rect().bottom() - top;
                    });
            });
            height
        };
        let one = render(1);
        let four = render(4);
        assert!(
            four <= one + 16.0,
            "four clips should fit in one row: {four} vs {one}"
        );
    }

    #[test]
    fn voice_effects_reflow_and_fit_window_widths() {
        let render = |width| {
            let ctx = egui::Context::default();
            apply_style(&ctx);
            let mut voice = config::VoiceCfg::default();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(width, 900.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::none().inner_margin(16.0))
                        .show(ctx, |ui| {
                            let right = ui.max_rect().right();
                            voice_effects(ui, &mut voice);
                            assert!(ui.min_rect().right() <= right + 1.0);
                        });
                },
            );
        };

        assert_eq!(voice_effect_columns(600.0), 1);
        assert_eq!(voice_effect_columns(760.0), 2);
        assert_eq!(voice_effect_columns(1180.0), 3);
        assert_eq!(voice_effect_columns(1600.0), 3);
        for width in [620.0, 760.0, 1180.0, 1600.0, 1920.0] {
            render(width);
        }
    }

    #[test]
    fn themes_include_nine_distinct_palette_choices() {
        assert_eq!(THEMES.len(), 9);
        assert_eq!(THEMES[0].0, "Фиолет");
        assert_eq!(THEMES[6].0, "Янтарь");
        assert_eq!(THEMES[7].0, "Иней");
        assert_eq!(THEMES[8].0, "Новый год");
        assert_ne!(THEMES[0].1.accent, THEMES[1].1.accent);
        assert_ne!(THEMES[0].1.accent, THEMES[6].1.accent);
        assert_ne!(THEMES[0].1.accent, THEMES[8].1.accent);
    }

    #[test]
    fn custom_titlebar_is_hidden_for_windows_frame() {
        assert!(custom_titlebar_enabled(false));
        assert!(!custom_titlebar_enabled(true));
    }

    #[test]
    fn login_screen_titlebar_starts_a_window_drag() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let (tx, _) = std::sync::mpsc::channel();
        let mut app = App::new_ui(Config::default(), tx, Shared::new());
        let start = egui::pos2(250.0, 16.0);
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(900.0, 650.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input(vec![]), |ctx| app.ui_auth_gate(ctx));
        let _ = ctx.run(input(vec![egui::Event::PointerMoved(start)]), |ctx| {
            app.ui_auth_gate(ctx)
        });
        let _ = ctx.run(
            input(vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }]),
            |ctx| app.ui_auth_gate(ctx),
        );
        let output = ctx.run(
            input(vec![egui::Event::PointerMoved(start + vec2(12.0, 0.0))]),
            |ctx| app.ui_auth_gate(ctx),
        );
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag)),
            "viewport commands were {:?}",
            commands
        );
    }

    #[test]
    fn custom_titlebar_fits_the_minimum_window_width() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let (tx, _) = std::sync::mpsc::channel();
        let mut app = App::new_ui(Config::default(), tx, Shared::new());
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(760.0, 600.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let right = ui.max_rect().right();
                    app.ui_window_titlebar(ui);
                    assert!(
                        ui.min_rect().right() <= right + 1.0,
                        "title bar right edge {} exceeded available edge {right}",
                        ui.min_rect().right()
                    );
                });
            },
        );
    }

    #[test]
    fn recap_button_uses_december_thirtieth_through_january_first() {
        let at = |year, month, day| seasonal_time::LocalMoment {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
        };
        assert!(recap_tab_visible(at(2026, 12, 30)));
        assert!(recap_tab_visible(at(2027, 1, 1)));
        assert!(!recap_tab_visible(at(2027, 1, 2)));
    }

    #[test]
    fn empty_recap_discloses_collection_start() {
        assert_eq!(
            collection_message("2026-12-19"),
            "Статистика собирается с 2026-12-19 и хранится на этом устройстве. Звуковые данные и содержимое файлов не сохраняются."
        );
    }

    #[test]
    fn volume_and_delay_fit_inside_a_compact_card() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(350.0, 400.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let right = ui.max_rect().right();
                sliders(ui, &mut 5.0, &mut 300.0);
                assert!(
                    ui.min_rect().right() <= right,
                    "sliders extend beyond their container"
                );
            });
        });
    }
}
