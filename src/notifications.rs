use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

pub const NOTIFICATIONS_URL: &str =
    "https://waywardfucker.waywardfckr.workers.dev/api/notifications";
const PAGE_SIZE: usize = 25;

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

    /// Обновляет ленту не чаще раза в 15 минут, пока окно программы открыто.
    pub fn start_if_needed(&mut self) {
        let due = self
            .last_request
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(900));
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
                let result = (|| -> Result<PageResponse, ()> {
                    let response = ureq::get(&url)
                        .timeout(Duration::from_secs(8))
                        .call()
                        .map_err(|_| ())?;
                    let text = response.into_string().map_err(|_| ())?;
                    serde_json::from_str(&text).map_err(|_| ())
                })();
                let _ = tx.send(result);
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
                                ui.label(RichText::new(&item.title).size(18.0).strong());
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
                                        RichText::new(&item.summary).strong().color(palette_dim()),
                                    );
                                    ui.add_space(5.0);
                                }
                                ui.add(egui::Label::new(&item.body).wrap());
                                if let Some(href) =
                                    item.href.as_deref().filter(|href| safe_https(href))
                                {
                                    ui.add_space(10.0);
                                    ui.hyperlink_to("Открыть ссылку  ↗", href);
                                }
                            } else if !item.summary.trim().is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new(&item.summary).color(palette_dim()));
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

fn empty_state(ui: &mut egui::Ui, title: &str, body: &str) {
    egui::Frame::none()
        .fill(Color32::from_rgb(27, 33, 43))
        .rounding(12.0)
        .inner_margin(20.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("✦")
                        .size(24.0)
                        .color(Color32::from_rgb(157, 128, 255)),
                );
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
