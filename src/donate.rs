//! Вкладка «Поддержать»: ссылки, QR-картинки и вспомогательное рисование (градиенты, сердце).

use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, Shape};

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

/// Страница проекта на внешней платформе.
pub struct Platform {
    pub name: &'static str,
    pub handle: &'static str,
    pub url: &'static str,
    pub qr: Option<&'static [u8]>,
}

/// Наши платформы. Чтобы добавить новую, достаточно дописать строку (QR-картинка необязательна).
pub const PLATFORMS: &[Platform] = &[Platform {
    name: "TikTok",
    handle: "@voice.mixer.wwproject",
    url: "https://www.tiktok.com/@voice.mixer.wwproject",
    qr: Some(TIKTOK_QR),
}];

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
    painter.add(Shape::mesh(mesh));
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
