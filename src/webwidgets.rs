//! Встроенные веб-виджеты DonateX: дочерние окна WebView2 (через wry), которые ставятся поверх
//! нужных прямоугольников интерфейса. Работает, если в Windows есть WebView2 Runtime
//! (он входит в состав Windows 11 и Microsoft Edge).

use eframe::egui::Rect;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{Rect as WRect, WebView, WebViewBuilder};

struct Slot {
    view: WebView,
    /// Последние выставленные границы (чтобы не дёргать окно каждый кадр) и признак «показан».
    last: Option<(i32, i32, u32, u32)>,
    shown: bool,
}

pub struct Widgets {
    slots: Vec<Slot>,
}

fn bounds(x: i32, y: i32, w: u32, h: u32) -> WRect {
    WRect {
        position: PhysicalPosition::new(x, y).into(),
        size: PhysicalSize::new(w, h).into(),
    }
}

impl Widgets {
    /// Создать по одному встроенному окну на каждую ссылку (сначала скрытые).
    pub fn create<W: HasWindowHandle>(
        parent: &W,
        urls: &[&str],
        bg: (u8, u8, u8, u8),
    ) -> Result<Self, String> {
        // данные WebView2 (кэш, куки) кладём в папку программы в %APPDATA%, а не рядом с exe
        if let Some(base) = std::env::var_os("APPDATA") {
            let dir = std::path::PathBuf::from(base)
                .join("VoiceMixer")
                .join("webview");
            let _ = std::fs::create_dir_all(&dir);
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
        }
        let mut slots = Vec::new();
        for url in urls {
            let view = WebViewBuilder::new()
                .with_url(*url)
                .with_bounds(bounds(0, 0, 10, 10))
                .with_background_color(bg)
                .build_as_child(parent)
                .map_err(|e| e.to_string())?;
            let _ = view.set_visible(false);
            slots.push(Slot {
                view,
                last: None,
                shown: false,
            });
        }
        Ok(Self { slots })
    }

    /// Поставить окно `idx` на прямоугольник `rect` (в точках egui) или скрыть, если `rect` равен None.
    pub fn place(&mut self, idx: usize, rect: Option<Rect>, pixels_per_point: f32) {
        let Some(s) = self.slots.get_mut(idx) else {
            return;
        };
        match rect {
            Some(r) => {
                let b = (
                    (r.min.x * pixels_per_point).round() as i32,
                    (r.min.y * pixels_per_point).round() as i32,
                    (r.width() * pixels_per_point).round().max(1.0) as u32,
                    (r.height() * pixels_per_point).round().max(1.0) as u32,
                );
                if s.last != Some(b) {
                    let _ = s.view.set_bounds(bounds(b.0, b.1, b.2, b.3));
                    s.last = Some(b);
                }
                if !s.shown {
                    let _ = s.view.set_visible(true);
                    s.shown = true;
                }
            }
            None => {
                if s.shown {
                    // вернуть фокус клавиатуры основному окну, иначе ввод в интерфейсе мог бы «залипнуть» в веб-странице
                    let _ = s.view.focus_parent();
                    let _ = s.view.set_visible(false);
                    s.shown = false;
                }
            }
        }
    }

    /// Загрузить страницы заново.
    pub fn reload(&self, urls: &[&str]) {
        for (s, url) in self.slots.iter().zip(urls) {
            let _ = s.view.load_url(url);
        }
    }
}
