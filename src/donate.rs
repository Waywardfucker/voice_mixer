//! Вкладка «Поддержать»: ссылки, QR-картинки и вспомогательное рисование (градиенты, сердце).

use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, RichText, Shape};
use serde::Deserialize;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub const PROXY_URL: &str = "https://waywardfucker.waywardfckr.workers.dev/api/donate";
const DATA_UNAVAILABLE: &str =
    "Данные DonateX сейчас недоступны. Страница поддержки продолжает работать.";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Goal {
    #[serde(rename = "title")]
    pub title: Option<String>,
    pub currency: Option<String>,
    pub current: Option<f64>,
    pub target: Option<f64>,
    pub percent: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Donator {
    #[serde(default, alias = "username", alias = "name")]
    pub name: String,
    #[serde(default, alias = "totalAmountInRub", alias = "amount")]
    pub amount: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Response {
    goal: Option<Goal>,
    #[serde(default)]
    top: Vec<Donator>,
    #[serde(rename = "updatedAt")]
    updated_at: Option<String>,
}

pub struct Data {
    value: Option<Response>,
    rx: Option<Receiver<Result<Response, ()>>>,
    loading: bool,
    error: bool,
    last_request: Option<Instant>,
    retry_after: Duration,
}

impl Data {
    pub fn new() -> Self {
        Self {
            value: None,
            rx: None,
            loading: false,
            error: false,
            last_request: None,
            retry_after: Duration::from_secs(60),
        }
    }

    pub fn start_if_needed(&mut self) {
        if self.loading {
            return;
        }
        let due = match self.last_request {
            None => self.value.is_none(),
            Some(t) => t.elapsed() >= self.retry_after,
        };
        if due {
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        if self.loading {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.loading = true;
        self.error = false;
        self.last_request = Some(Instant::now());
        let result = thread::Builder::new()
            .name("donatex".into())
            .spawn(move || {
                let result = (|| -> Result<Response, ()> {
                    let response = crate::net::request_with_retry(|| {
                        crate::net::agent()
                            .get(PROXY_URL)
                            .timeout(Duration::from_secs(10))
                            .call()
                    })
                    .map_err(|_| ())?;
                    if response.status() != 200 {
                        return Err(());
                    }
                    let text = response.into_string().map_err(|_| ())?;
                    serde_json::from_str(&text).map_err(|_| ())
                })();
                let _ = tx.send(result);
            });
        if result.is_err() {
            self.rx = None;
            self.loading = false;
            self.error = true;
            self.last_request = Some(Instant::now());
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(value)) => {
                self.value = Some(value);
                self.loading = false;
                self.retry_after = Duration::from_secs(60);
                ctx.request_repaint();
            }
            Ok(Err(())) => {
                self.error = true;
                self.loading = false;
                self.last_request = Some(Instant::now());
                self.retry_after = Duration::from_secs(60);
                ctx.request_repaint_after(self.retry_after);
            }
            Err(TryRecvError::Disconnected) => {
                self.error = true;
                self.loading = false;
                self.last_request = Some(Instant::now());
                self.retry_after = Duration::from_secs(60);
                ctx.request_repaint_after(self.retry_after);
            }
            Err(TryRecvError::Empty) => {
                self.rx = Some(rx);
            }
        }
    }

    pub fn ui(&self, ui: &mut egui::Ui, surface: Color32, dim: Color32) {
        if self.loading && self.value.is_none() {
            egui::Frame::none()
                .fill(surface)
                .rounding(12.0)
                .inner_margin(18.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Загружаем статистику DonateX")
                                .size(16.0)
                                .color(dim),
                        );
                    });
                });
        }
        if self.error && self.value.is_none() {
            egui::Frame::none()
                .fill(mix(surface, Color32::from_rgb(230, 177, 95), 0.1))
                .rounding(12.0)
                .inner_margin(16.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Статистика временно недоступна").strong());
                    ui.label(RichText::new(DATA_UNAVAILABLE).color(dim));
                    ui.hyperlink_to("Открыть DonateX", DONATE_URL);
                });
        }
        if let Some(v) = &self.value {
            ui.vertical(|ui| {
                let gap = 14.0;
                egui::Frame::none()
                    .fill(surface)
                    .rounding(12.0)
                    .inner_margin(20.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(0.0);
                        let (title, cur, target, currency, percent) = if let Some(g) = &v.goal {
                            (
                                g.title.as_deref().unwrap_or("На развитие проекта"),
                                g.current.unwrap_or(0.0).max(0.0),
                                g.target.unwrap_or(0.0).max(0.0),
                                g.currency.as_deref().unwrap_or("RUB"),
                                g.percent.unwrap_or(0.0),
                            )
                        } else {
                            ("Активной цели нет", 0.0, 0.0, "RUB", 0.0)
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(title).size(24.0).strong());
                            ui.label(
                                RichText::new(format!("{cur:.0} / {target:.0} {currency}"))
                                    .size(16.0)
                                    .color(dim),
                            );
                        });
                        ui.add_space(10.0);
                        let available = ui.available_width();
                        let target_progress = (percent / 100.0).clamp(0.0, 1.0) as f32;
                        let progress = ui.ctx().animate_value_with_time(
                            egui::Id::new("donatex-goal-progress"),
                            target_progress,
                            0.75,
                        );
                        ui.add(
                            egui::ProgressBar::new(progress)
                                .desired_width(available)
                                .desired_height(26.0)
                                .text(format!("{percent:.0}%")),
                        );
                    });
                ui.add_space(gap);
                egui::Frame::none()
                    .fill(surface)
                    .rounding(12.0)
                    .inner_margin(20.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(0.0);
                        ui.label(
                            RichText::new("Топ донатеров за месяц")
                                .size(20.0)
                                .color(dim),
                        );
                        ui.add_space(8.0);
                        if v.top.is_empty() {
                            ui.add_space(12.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Пока нет донатов за этот месяц — стань первым!")
                                        .size(17.0)
                                        .color(dim),
                                );
                            });
                        }
                        let max_amount = v
                            .top
                            .iter()
                            .take(10)
                            .map(|d| d.amount.max(0.0))
                            .fold(0.0_f64, f64::max);
                        for (i, d) in v.top.iter().take(10).enumerate() {
                            let target = if max_amount > 0.0 {
                                (d.amount.max(0.0) / max_amount) as f32
                            } else {
                                0.0
                            };
                            let progress = ui.ctx().animate_value_with_time(
                                egui::Id::new(("donatex-top-progress", i)),
                                target,
                                0.6,
                            );
                            egui::Frame::none()
                                .fill(mix(surface, Color32::WHITE, 0.025))
                                .rounding(8.0)
                                .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(format!("#{:02}", i + 1))
                                                .size(15.0)
                                                .strong()
                                                .color(Color32::from_rgb(230, 190, 60)),
                                        );
                                        ui.label(RichText::new(&d.name).size(16.0));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{:.0} RUB",
                                                        d.amount.max(0.0)
                                                    ))
                                                    .size(15.0)
                                                    .strong(),
                                                );
                                            },
                                        );
                                    });
                                    ui.add(
                                        egui::ProgressBar::new(progress)
                                            .desired_height(4.0)
                                            .fill(Color32::from_rgb(150, 120, 255)),
                                    );
                                });
                            ui.add_space(6.0);
                        }
                        if self.error {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(
                                    "Показаны последние загруженные данные. Обновление временно недоступно.",
                                )
                                .small()
                                .color(dim),
                            );
                        }
                    });
            });
            if let Some(t) = &v.updated_at {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("Данные обновлены: {}", format_updated(t)))
                        .small()
                        .color(dim),
                );
            }
        }
    }
}

fn format_updated(value: &str) -> String {
    let time = value.split('T').nth(1).unwrap_or(value);
    let time = time.split('.').next().unwrap_or(time).trim_end_matches('Z');
    if time.chars().count() >= 8 {
        time.chars().take(8).collect()
    } else {
        "только что".into()
    }
}

/// Страница доната на DonateX (на неё ведёт и QR-код).
pub const DONATE_URL: &str = "https://donatex.gg/donate/waywardfucker";
/// Виджет «Цель сбора» (страница открывается в браузере).
pub const GOAL_WIDGET_URL: &str =
    "https://donatex.gg/widgets/donation-goal/725c3e53-c1a3-4bc3-96dc-e44130d6ab32";
/// Виджет «Топ донатеров за месяц» (страница открывается в браузере).
pub const TOP_WIDGET_URL: &str =
    "https://donatex.gg/widgets/top-donators/52967df3-598f-4197-89e1-5ce99dc80b43";

/// QR-код страницы доната.
pub const DONATE_QR: &[u8] = include_bytes!("../assets/donatex_qr.png");
const TIKTOK_QR: &[u8] = include_bytes!("../assets/tiktok_qr.png");
const YOUTUBE_QR: &[u8] = include_bytes!("../assets/youtube_qr.png");

/// Страница проекта на внешней платформе.
pub struct Platform {
    pub name: &'static str,
    pub icon: &'static str,
    pub handle: &'static str,
    pub url: &'static str,
    pub qr: Option<&'static [u8]>,
    pub qr_size: f32,
}

/// Наши платформы. Чтобы добавить новую, достаточно дописать строку (QR-картинка необязательна).
pub const PLATFORMS: &[Platform] = &[
    Platform {
        name: "TikTok",
        icon: "♫",
        handle: "@voice.mixer.wwproject",
        url: "https://www.tiktok.com/@voice.mixer.wwproject",
        qr: Some(TIKTOK_QR),
        qr_size: 184.0,
    },
    Platform {
        name: "YouTube",
        icon: "▶",
        handle: "@VOICEMIXER",
        url: "https://www.youtube.com/@VOICEMIXER",
        qr: Some(YOUTUBE_QR),
        qr_size: 184.0,
    },
];

/// Загрузить PNG из памяти в текстуру egui.
pub fn load_png(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ctx.load_texture(
        name,
        egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
        egui::TextureOptions::LINEAR,
    ))
}

/// Смешать два цвета (t от 0 до 1).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Скруглённый прямоугольник с горизонтальным градиентом.
pub fn gradient_rounded(painter: &Painter, rect: Rect, radius: f32, left: Color32, right: Color32) {
    painter.add(gradient_mesh(rect, radius, left, right));
}

pub fn gradient_at(
    painter: &Painter,
    index: egui::layers::ShapeIdx,
    rect: Rect,
    radius: f32,
    left: Color32,
    right: Color32,
) {
    painter.set(index, gradient_mesh(rect, radius, left, right));
}

fn gradient_mesh(rect: Rect, radius: f32, left: Color32, right: Color32) -> Mesh {
    const N: usize = 8;
    let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0_f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut pts: Vec<Pos2> = Vec::new();
    for (c, start) in corners {
        for k in 0..=N {
            let a = (start + 90.0 * k as f32 / N as f32).to_radians();
            pts.push(Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r));
        }
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), mix(left, right, 0.5));
    for p in &pts {
        let t = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        mesh.colored_vertex(*p, mix(left, right, t));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    mesh
}

/// Сердечко (в шрифте egui нет подходящего символа, поэтому рисуем вручную). `size` — половина ширины.
pub fn heart(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    const N: usize = 40;
    let mut pts: Vec<Pos2> = Vec::with_capacity(N);
    for i in 0..N {
        let t = i as f32 / N as f32 * std::f32::consts::TAU;
        let x = 16.0 * t.sin().powi(3);
        let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
        pts.push(Pos2::new(
            center.x + x / 16.0 * size,
            center.y - (y - 2.5) / 16.0 * size,
        ));
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for p in &pts {
        mesh.colored_vertex(*p, color);
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(mesh));
}

pub struct SupportAnimation {
    origin: Pos2,
    started: f64,
}

impl SupportAnimation {
    const FLIGHT: f32 = 0.42;
    const BURST: f32 = 0.68;

    pub fn new(origin: Pos2, started: f64) -> Self {
        Self { origin, started }
    }

    fn elapsed(&self, now: f64) -> f32 {
        (now - self.started).max(0.0) as f32
    }

    fn ease(t: f32) -> f32 {
        1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
    }

    fn heart_position(&self, now: f64, center: Pos2) -> Pos2 {
        let t = Self::ease(self.elapsed(now) / Self::FLIGHT);
        self.origin.lerp(center, t) - egui::vec2(0.0, 72.0 * t * (1.0 - t))
    }

    pub fn reveal(&self, now: f64) -> f32 {
        Self::ease((self.elapsed(now) - Self::FLIGHT) / 0.44)
    }

    pub fn active(&self, now: f64) -> bool {
        self.elapsed(now) < Self::FLIGHT + Self::BURST
    }

    pub fn paint(&self, ctx: &egui::Context, now: f64, accent: Color32, accent_light: Color32) {
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("support_burst"),
        ));
        let center = ctx.screen_rect().center();
        let elapsed = self.elapsed(now);
        if elapsed < Self::FLIGHT {
            heart(
                &painter,
                self.heart_position(now, center),
                7.0 + 22.0 * Self::ease(elapsed / Self::FLIGHT),
                accent_light,
            );
        } else {
            let t = ((elapsed - Self::FLIGHT) / Self::BURST).clamp(0.0, 1.0);
            for i in 0..32 {
                let dir = egui::Vec2::angled(i as f32 * 2.399_963);
                let radius = 45.0 + ((i * 47) % 113) as f32;
                let pos = center + dir * radius * Self::ease(t) + egui::vec2(0.0, 36.0 * t * t);
                let color = mix(accent, accent_light, (i % 7) as f32 / 6.0)
                    .gamma_multiply((1.0 - t).powi(2));
                if i % 4 == 0 {
                    heart(&painter, pos, 4.0 + (i % 3) as f32, color);
                } else {
                    painter.line_segment(
                        [pos - dir * (3.0 + 6.0 * (1.0 - t)), pos],
                        egui::Stroke::new(2.0_f32, color),
                    );
                }
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod animation_tests {
    use super::*;
    #[test]
    fn donate_animation_lands_before_revealing_content_and_expires() {
        let end = Pos2::new(400.0, 300.0);
        let fx = SupportAnimation::new(Pos2::ZERO, 10.0);
        assert_eq!(fx.heart_position(10.0, end), Pos2::ZERO);
        assert_eq!(fx.heart_position(11.0, end), end);
        assert_eq!(fx.reveal(10.2), 0.0);
        assert!(fx.reveal(10.5) > 0.0);
        assert!(fx.active(10.5));
        assert!(!fx.active(11.5));
    }

    #[test]
    fn youtube_is_listed_as_a_clickable_platform() {
        let youtube = PLATFORMS.iter().find(|platform| platform.name == "YouTube");
        assert_eq!(
            youtube.map(|platform| platform.url),
            Some("https://www.youtube.com/@VOICEMIXER")
        );
        assert!(image::load_from_memory(YOUTUBE_QR).is_ok());
    }

    #[test]
    fn tiktok_qr_uses_a_large_square_canvas_and_display_size() {
        let tiktok = PLATFORMS
            .iter()
            .find(|platform| platform.name == "TikTok")
            .expect("TikTok platform must be listed");
        let image = image::load_from_memory(TIKTOK_QR).expect("TikTok QR must decode");
        assert_eq!((image.width(), image.height()), (720, 720));
        assert!(tiktok.qr_size >= 160.0);
    }

    #[test]
    fn all_platform_qr_codes_use_the_same_display_size() {
        let sizes = PLATFORMS
            .iter()
            .filter(|platform| platform.qr.is_some())
            .map(|platform| platform.qr_size)
            .collect::<Vec<_>>();
        assert!(sizes.len() >= 2);
        assert!(sizes.iter().all(|size| *size == sizes[0]));
    }

    #[test]
    fn donation_fallback_does_not_expose_the_api_endpoint() {
        assert!(!DATA_UNAVAILABLE.contains("workers.dev"));
        assert!(DATA_UNAVAILABLE.contains("DonateX"));
    }
}
