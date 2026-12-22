use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub const NOTIFICATIONS_URL: &str =
    "https://waywardfucker.waywardfckr.workers.dev/api/notifications";
const PAGE_SIZE: usize = 25;
const NORMAL_REFRESH_INTERVAL: Duration = Duration::from_secs(15 * 60);
const FAILED_REQUEST_RETRY_INTERVAL: Duration = Duration::from_secs(30);

fn notification_retry_delay(failed: bool) -> Duration {
    if failed {
        FAILED_REQUEST_RETRY_INTERVAL
    } else {
        NORMAL_REFRESH_INTERVAL
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MediaAsset {
    pub id: i64,
    pub name: String,
    #[serde(rename = "mediaType")]
    pub media_type: String,
    pub size: usize,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Notification {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub body: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub href: Option<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub media: Vec<MediaAsset>,
}

#[derive(Deserialize)]
struct PageResponse {
    #[serde(default)]
    notifications: Vec<Notification>,
    #[serde(default)]
    #[serde(rename = "hasMore")]
    has_more: bool,
}

enum RequestKind {
    Refresh,
    Older,
}

struct PendingRequest {
    rx: Receiver<Result<PageResponse, ()>>,
    kind: RequestKind,
}

pub struct Center {
    items: Vec<Notification>,
    markdown_cache: egui_commonmark::CommonMarkCache,
    read_ids: HashSet<i64>,
    expanded_ids: HashSet<i64>,
    pending: Option<PendingRequest>,
    loading: bool,
    loading_older: bool,
    error: bool,
    has_more: bool,
    last_request: Option<Instant>,
}

impl Center {
    pub fn new(read_ids: &[i64]) -> Self {
        Self {
            items: Vec::new(),
            markdown_cache: egui_commonmark::CommonMarkCache::default(),
            read_ids: read_ids.iter().copied().collect(),
            expanded_ids: HashSet::new(),
            pending: None,
            loading: false,
            loading_older: false,
            error: false,
            has_more: false,
            last_request: None,
        }
    }

    /// Проверяет обновления каждые 15 минут и повторяет неудачный запрос через 30 секунд.
    pub fn start_if_needed(&mut self) {
        let interval = notification_retry_delay(self.error);
        let due = self
            .last_request
            .is_none_or(|last| last.elapsed() >= interval);
        if due && !self.loading {
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        if self.loading {
            return;
        }
        self.request(None, RequestKind::Refresh);
    }

    fn load_older(&mut self) {
        if self.loading || !self.has_more {
            return;
        }
        if let Some(id) = self.items.iter().map(|item| item.id).min() {
            self.request(Some(id), RequestKind::Older);
        }
    }

    fn request(&mut self, before: Option<i64>, kind: RequestKind) {
        let url = match before {
            Some(id) => format!("{NOTIFICATIONS_URL}?limit={PAGE_SIZE}&before={id}"),
            None => format!("{NOTIFICATIONS_URL}?limit={PAGE_SIZE}"),
        };
        let (tx, rx) = mpsc::channel();
        self.loading = true;
        self.loading_older = before.is_some();
        self.error = false;
        self.last_request = Some(Instant::now());
        let spawned = thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                let _ = tx.send(fetch_page(&url));
            });
        if spawned.is_ok() {
            self.pending = Some(PendingRequest { rx, kind });
        } else {
            self.loading = false;
            self.loading_older = false;
            self.error = true;
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(pending) = self.pending.take() else {
            return false;
        };
        match pending.rx.try_recv() {
            Ok(Ok(page)) => {
                match pending.kind {
                    RequestKind::Refresh => self.items = page.notifications,
                    RequestKind::Older => {
                        let known: HashSet<i64> = self.items.iter().map(|item| item.id).collect();
                        self.items.extend(
                            page.notifications
                                .into_iter()
                                .filter(|item| !known.contains(&item.id)),
                        );
                    }
                }
                self.has_more = page.has_more;
                self.loading = false;
                self.loading_older = false;
                self.error = false;
                ctx.request_repaint();
                false
            }
            Ok(Err(())) | Err(TryRecvError::Disconnected) => {
                self.loading = false;
                self.loading_older = false;
                self.error = true;
                ctx.request_repaint_after(Duration::from_secs(900));
                true
            }
            Err(TryRecvError::Empty) => {
                self.pending = Some(pending);
                false
            }
        }
    }

    pub fn unread_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| !self.read_ids.contains(&item.id))
            .count()
    }

    fn mark_all_read(&mut self) -> bool {
        let before = self.read_ids.len();
        self.read_ids.extend(self.items.iter().map(|item| item.id));
        self.read_ids.len() != before
    }

    pub fn read_ids(&self) -> Vec<i64> {
        let mut ids: Vec<_> = self.read_ids.iter().copied().collect();
        ids.sort_unstable();
        // Keep config files compact while retaining ample history for a typical archive.
        if ids.len() > 1000 {
            ids.drain(..ids.len() - 1000);
        }
        ids
    }

    /// Renders the project-post archive. Expanding a post marks it as read.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed_read_state = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Новости проекта").size(25.0).strong());
                ui.label(
                    RichText::new("Обновления, заметки и сообщения от автора")
                        .small()
                        .color(palette_dim()),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⟳  Обновить").clicked() {
                    self.refresh();
                }
                if self.unread_count() > 0 && ui.button("Прочитать всё").clicked() {
                    changed_read_state |= self.mark_all_read();
                }
            });
        });
        ui.add_space(14.0);

        if self.loading && self.items.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Ищем последние записи…").color(palette_dim()));
            });
        } else if self.error && self.items.is_empty() {
            empty_state(
                ui,
                "Связь с лентой пока недоступна",
                "Проверьте подключение и попробуйте ещё раз.",
            );
        } else if self.items.is_empty() {
            empty_state(
                ui,
                "Здесь пока тихо",
                "Когда появятся новости, они сохранятся здесь.",
            );
        }

        for (index, item) in self.items.iter().enumerate() {
            let is_read = self.read_ids.contains(&item.id);
            let expanded = self.expanded_ids.contains(&item.id);
            let title = without_emoji_variation_selectors(&item.title);
            let accent = match item.kind.as_str() {
                "important" => Color32::from_rgb(246, 182, 76),
                "release" => Color32::from_rgb(80, 218, 175),
                "community" => Color32::from_rgb(104, 164, 255),
                _ => Color32::from_rgb(157, 128, 255),
            };
            let frame_fill = if is_read {
                Color32::from_rgb(27, 33, 43)
            } else {
                Color32::from_rgb(34, 39, 55)
            };
            egui::Frame::none()
                .fill(frame_fill)
                .stroke(Stroke::new(
                    1.0_f32,
                    accent.gamma_multiply(if is_read { 0.38 } else { 0.8 }),
                ))
                .rounding(12.0)
                .inner_margin(egui::Margin::symmetric(16.0, 14.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(if item.pinned { "◆" } else { "●" }).color(accent),
                            );
                        });
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                let category = kind_label(&item.kind);
                                ui.label(
                                    RichText::new(category.to_uppercase())
                                        .size(10.0)
                                        .strong()
                                        .color(accent),
                                );
                                if let Some(date) = item.created_at.as_deref() {
                                    ui.label(
                                        RichText::new(format_date(date))
                                            .small()
                                            .color(palette_dim()),
                                    );
                                }
                                if item.pinned {
                                    ui.label(
                                        RichText::new("ЗАКРЕПЛЕНО")
                                            .size(10.0)
                                            .strong()
                                            .color(accent),
                                    );
                                }
                                if !is_read {
                                    ui.label(
                                        RichText::new("НОВОЕ")
                                            .size(10.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    );
                                }
                            });
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(title).size(18.0).strong());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let label = if expanded {
                                            "Свернуть  ↑"
                                        } else {
                                            "Читать  ↓"
                                        };
                                        if ui.small_button(label).clicked() {
                                            if expanded {
                                                self.expanded_ids.remove(&item.id);
                                            } else {
                                                self.expanded_ids.insert(item.id);
                                                changed_read_state |= self.read_ids.insert(item.id);
                                            }
                                        }
                                    },
                                );
                            });
                            if expanded {
                                ui.add_space(8.0);
                                if !item.summary.trim().is_empty() {
                                    ui.label(
                                        RichText::new(without_emoji_variation_selectors(
                                            &item.summary,
                                        ))
                                        .strong()
                                        .color(palette_dim()),
                                    );
                                    ui.add_space(5.0);
                                }
                                // The CommonMark fetch feature loads linked images. Keep author text
                                // from triggering third-party requests, then append only uploads
                                // served by this project's media endpoint.
                                let mut body = without_emoji_variation_selectors(&item.body)
                                    .replace("![", "\\![");
                                for media in &item.media {
                                    if media
                                        .url
                                        .strip_prefix("/api/media/")
                                        .is_some_and(|id| id.parse::<u64>().is_ok())
                                    {
                                        let url = format!(
                                            "https://waywardfucker.waywardfckr.workers.dev{}",
                                            media.url
                                        );
                                        body.push_str(&format!(
                                            "\n\n![{}]({url})",
                                            markdown_alt(&media.name)
                                        ));
                                    }
                                }
                                egui_commonmark::CommonMarkViewer::new().show(
                                    ui,
                                    &mut self.markdown_cache,
                                    &body,
                                );
                                if let Some(href) =
                                    item.href.as_deref().filter(|href| safe_https(href))
                                {
                                    ui.add_space(10.0);
                                    ui.hyperlink_to("Открыть ссылку  ↗", href);
                                }
                            } else if !item.summary.trim().is_empty() {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(without_emoji_variation_selectors(&item.summary))
                                        .color(palette_dim()),
                                );
                            }
                        });
                    });
                });
            if index + 1 < self.items.len() {
                ui.add_space(8.0);
                let (line, _) = ui.allocate_exact_size(egui::vec2(2.0, 8.0), Sense::hover());
                ui.painter().line_segment(
                    [line.center_top(), line.center_bottom()],
                    Stroke::new(1.0_f32, accent.gamma_multiply(0.32)),
                );
            }
        }

        if self.loading_older {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Загружаем архив…").color(palette_dim()));
            });
        } else if self.has_more && ui.button("Показать более ранние записи").clicked()
        {
            self.load_older();
        }
        changed_read_state
    }
}

fn palette_dim() -> Color32 {
    Color32::from_rgb(145, 158, 174)
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "important" => "Важное",
        "release" => "Релиз",
        "community" => "Сообщество",
        _ => "Заметка",
    }
}

fn format_date(value: &str) -> String {
    value
        .get(..10)
        .filter(|date| date.len() == 10)
        .map(|date| date.replace('-', "."))
        .unwrap_or_else(|| value.to_owned())
}

fn safe_https(value: &str) -> bool {
    value.starts_with("https://") && !value.contains('@')
}

fn markdown_alt(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('\n', " ")
}

fn without_emoji_variation_selectors(text: &str) -> String {
    text.chars()
        .filter(|character| !matches!(*character, '\u{fe0e}' | '\u{fe0f}'))
        .collect::<String>()
        .replace("🎙", "[микрофон]")
        .replace("🙂", ":)")
}

fn fetch_page(url: &str) -> Result<PageResponse, ()> {
    let response = ureq::get(url)
        .set("User-Agent", "Voice-Mixer")
        .set("Accept", "application/json")
        .timeout(Duration::from_secs(8))
        .call()
        .map_err(|_| ())?;
    let text = response.into_string().map_err(|_| ())?;
    serde_json::from_str(&text).map_err(|_| ())
}

fn empty_state_sparkle_vertices(
    center: egui::Pos2,
    radius: f32,
) -> ([egui::Pos2; 4], [egui::Pos2; 4]) {
    let inner = radius * 0.24;
    let vertical = [
        center + egui::vec2(0.0, -radius),
        center + egui::vec2(inner, 0.0),
        center + egui::vec2(0.0, radius),
        center + egui::vec2(-inner, 0.0),
    ];
    let horizontal = [
        center + egui::vec2(radius, 0.0),
        center + egui::vec2(0.0, inner),
        center + egui::vec2(-radius, 0.0),
        center + egui::vec2(0.0, -inner),
    ];
    (vertical, horizontal)
}

fn empty_state(ui: &mut egui::Ui, title: &str, body: &str) {
    egui::Frame::none()
        .fill(Color32::from_rgb(27, 33, 43))
        .rounding(12.0)
        .inner_margin(20.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                let color = Color32::from_rgb(157, 128, 255);
                let (vertical, horizontal) = empty_state_sparkle_vertices(icon_rect.center(), 8.0);
                let painter = ui.painter();
                painter.add(egui::Shape::convex_polygon(
                    vertical.to_vec(),
                    color,
                    Stroke::NONE,
                ));
                painter.add(egui::Shape::convex_polygon(
                    horizontal.to_vec(),
                    color,
                    Stroke::NONE,
                ));
                ui.label(RichText::new(title).strong());
                ui.label(RichText::new(body).small().color(palette_dim()));
            });
        });
    ui.add_space(12.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_feed_request_uses_the_voice_mixer_user_agent() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                request.push_str(&line);
            }

            let body = r#"{"notifications":[],"hasMore":false}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
            request
        });

        let page = fetch_page(&format!("http://{address}/api/notifications")).unwrap();
        assert!(page.notifications.is_empty());
        assert!(!page.has_more);
        let request = server.join().unwrap();
        assert!(request.contains("User-Agent: Voice-Mixer\r\n"));
        assert!(request.contains("Accept: application/json\r\n"));
    }

    #[test]
    fn failed_feed_requests_retry_faster_than_normal_refreshes() {
        assert_eq!(notification_retry_delay(false), Duration::from_secs(900));
        assert_eq!(notification_retry_delay(true), Duration::from_secs(30));
    }

    #[test]
    fn empty_state_sparkle_uses_centered_vector_diamonds() {
        let center = egui::pos2(12.0, 20.0);
        let (vertical, horizontal) = empty_state_sparkle_vertices(center, 8.0);

        assert_eq!(vertical[0], egui::pos2(12.0, 12.0));
        assert_eq!(vertical[2], egui::pos2(12.0, 28.0));
        assert_eq!(horizontal[0], egui::pos2(20.0, 20.0));
        assert_eq!(horizontal[2], egui::pos2(4.0, 20.0));
    }

    #[test]
    fn unsupported_emoji_are_mapped_to_glyphs_present_in_all_interface_fonts() {
        assert_eq!(
            without_emoji_variation_selectors("🎙️ кофе 🙂 ☕"),
            "[микрофон] кофе :) ☕"
        );
    }

    #[test]
    fn page_response_accepts_optional_summary_and_pin_fields() {
        let page: PageResponse = serde_json::from_str(
            r#"{"notifications":[{"id":7,"title":"Обновление","body":"Полный текст"}],"has_more":false}"#,
        )
        .unwrap();
        assert_eq!(page.notifications[0].summary, "");
        assert!(!page.notifications[0].pinned);
        assert!(!page.has_more);
    }

    #[test]
    fn links_are_limited_to_https_urls_without_credentials() {
        assert!(safe_https("https://example.com/news"));
        assert!(!safe_https("http://example.com/news"));
        assert!(!safe_https("https://user@example.com/"));
    }
}
