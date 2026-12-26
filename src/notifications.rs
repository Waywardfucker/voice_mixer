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
const REACTION_OPTIONS: [(&str, &str); 5] = [
    ("👍", "👍"),
    ("❤️", "❤️"),
    ("🎉", "🎉"),
    (":vm_mic:", "🎤"),
    (":vm_heart:", "💜"),
];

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
    #[serde(default)]
    pub reactions: Vec<ReactionCount>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ReactionCount {
    pub reaction: String,
    pub count: u32,
    #[serde(default)]
    pub mine: bool,
}

#[derive(Deserialize)]
struct PageResponse {
    #[serde(default)]
    notifications: Vec<Notification>,
    #[serde(default)]
    #[serde(rename = "hasMore")]
    has_more: bool,
}

#[derive(Deserialize)]
struct ReactionResponse {
    #[serde(default)]
    reactions: Vec<ReactionCount>,
}

enum RequestKind {
    Refresh,
    Older,
}

struct PendingRequest {
    rx: Receiver<Result<PageResponse, ()>>,
    kind: RequestKind,
}

struct PendingReaction {
    notification_id: i64,
    rx: Receiver<Result<Vec<ReactionCount>, ()>>,
}

pub struct Center {
    items: Vec<Notification>,
    markdown_cache: egui_commonmark::CommonMarkCache,
    read_ids: HashSet<i64>,
    expanded_ids: HashSet<i64>,
    pending: Option<PendingRequest>,
    pending_reactions: Vec<PendingReaction>,
    pending_reaction_ids: HashSet<i64>,
    loading: bool,
    loading_older: bool,
    error: bool,
    reaction_error: bool,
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
            pending_reactions: Vec::new(),
            pending_reaction_ids: HashSet::new(),
            loading: false,
            loading_older: false,
            error: false,
            reaction_error: false,
            has_more: false,
            last_request: None,
        }
    }

    /// Проверяет обновления каждые 15 минут и повторяет неудачный запрос через 30 секунд.
    pub fn start_if_needed(&mut self, token: Option<&str>) {
        let interval = notification_retry_delay(self.error);
        let due = self
            .last_request
            .is_none_or(|last| last.elapsed() >= interval);
        if due && !self.loading {
            self.refresh(token);
        }
    }

    pub fn refresh(&mut self, token: Option<&str>) {
        if self.loading {
            return;
        }
        self.request(None, RequestKind::Refresh, token);
    }

    fn load_older(&mut self, token: Option<&str>) {
        if self.loading || !self.has_more {
            return;
        }
        if let Some(id) = self.items.iter().map(|item| item.id).min() {
            self.request(Some(id), RequestKind::Older, token);
        }
    }

    fn request(&mut self, before: Option<i64>, kind: RequestKind, token: Option<&str>) {
        let url = match before {
            Some(id) => format!("{NOTIFICATIONS_URL}?limit={PAGE_SIZE}&before={id}"),
            None => format!("{NOTIFICATIONS_URL}?limit={PAGE_SIZE}"),
        };
        let (tx, rx) = mpsc::channel();
        let token = token.map(str::to_owned);
        self.loading = true;
        self.loading_older = before.is_some();
        self.error = false;
        self.last_request = Some(Instant::now());
        let spawned = thread::Builder::new()
            .name("notifications".into())
            .spawn(move || {
                let _ = tx.send(fetch_page(&url, token.as_deref()));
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
        let mut feed_failed = false;
        if let Some(pending) = self.pending.take() {
            match pending.rx.try_recv() {
                Ok(Ok(page)) => {
                    match pending.kind {
                        RequestKind::Refresh => self.items = page.notifications,
                        RequestKind::Older => {
                            let known: HashSet<i64> =
                                self.items.iter().map(|item| item.id).collect();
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
                }
                Ok(Err(())) | Err(TryRecvError::Disconnected) => {
                    self.loading = false;
                    self.loading_older = false;
                    self.error = true;
                    ctx.request_repaint_after(notification_retry_delay(true));
                    feed_failed = true;
                }
                Err(TryRecvError::Empty) => self.pending = Some(pending),
            }
        }

        for pending in std::mem::take(&mut self.pending_reactions) {
            match pending.rx.try_recv() {
                Ok(Ok(reactions)) => {
                    if let Some(item) = self
                        .items
                        .iter_mut()
                        .find(|item| item.id == pending.notification_id)
                    {
                        item.reactions = reactions;
                    }
                    self.pending_reaction_ids.remove(&pending.notification_id);
                    self.reaction_error = false;
                    ctx.request_repaint();
                }
                Ok(Err(())) | Err(TryRecvError::Disconnected) => {
                    self.pending_reaction_ids.remove(&pending.notification_id);
                    self.reaction_error = true;
                    ctx.request_repaint();
                }
                Err(TryRecvError::Empty) => self.pending_reactions.push(pending),
            }
        }
        feed_failed
    }

    fn toggle_reaction(&mut self, token: Option<&str>, notification_id: i64, reaction: &str) {
        let Some(token) = token.filter(|token| !token.is_empty()) else {
            return;
        };
        if !self.pending_reaction_ids.insert(notification_id) {
            return;
        }
        let token = token.to_owned();
        let reaction = reaction.to_owned();
        let url = format!("{NOTIFICATIONS_URL}/{notification_id}/reactions");
        let (tx, rx) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("notification-reaction".into())
            .spawn(move || {
                let _ = tx.send(post_reaction(&url, &token, &reaction));
            });
        if spawned.is_ok() {
            self.pending_reactions.push(PendingReaction {
                notification_id,
                rx,
            });
            self.reaction_error = false;
        } else {
            self.pending_reaction_ids.remove(&notification_id);
            self.reaction_error = true;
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
    pub fn ui(&mut self, ui: &mut egui::Ui, token: Option<&str>) -> bool {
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
                    self.refresh(token);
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

        let mut reaction_actions = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let is_read = self.read_ids.contains(&item.id);
            let expanded = self.expanded_ids.contains(&item.id);
            let title = replace_brand_emoji_fallbacks(&normalize_emoji_text(&item.title));
            let post_reactions = item.reactions.clone();
            let my_reaction_count = post_reactions.iter().filter(|entry| entry.mine).count();
            let post_id = item.id;
            let reaction_pending = self.pending_reaction_ids.contains(&item.id);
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
                                        RichText::new(replace_brand_emoji_fallbacks(
                                            &normalize_emoji_text(&item.summary),
                                        ))
                                        .strong()
                                        .color(palette_dim()),
                                    );
                                    ui.add_space(5.0);
                                }
                                // The CommonMark fetch feature loads linked images. Keep author text
                                // from triggering third-party requests, then append only uploads
                                // served by this project's media endpoint.
                                let mut body = normalize_emoji_text(&item.body)
                                    .replace("![", "\\![");
                                body = expand_brand_emoji_images(&body);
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
                                    RichText::new(replace_brand_emoji_fallbacks(
                                            &normalize_emoji_text(&item.summary),
                                    ))
                                    .color(palette_dim()),
                                );
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Реакции").small().color(palette_dim()));
                                for (reaction, symbol) in REACTION_OPTIONS {
                                    let current = post_reactions
                                        .iter()
                                        .find(|entry| entry.reaction == reaction);
                                    let count = current.map_or(0, |entry| entry.count);
                                    let mine = current.is_some_and(|entry| entry.mine);
                                    let fill = if mine {
                                        Color32::from_rgb(66, 55, 96)
                                    } else {
                                        Color32::from_rgb(29, 35, 47)
                                    };
                                    let stroke = if mine {
                                        Stroke::new(1.0_f32, Color32::from_rgb(157, 128, 255))
                                    } else {
                                        Stroke::new(1.0_f32, Color32::from_rgb(54, 63, 78))
                                    };
                                    let button = egui::Button::new(format!("{symbol} {count}"))
                                        .fill(fill)
                                        .stroke(stroke)
                                        .rounding(9.0);
                                    if ui
                                        .add_enabled(
                                            token.is_some()
                                                && !reaction_pending
                                                && (mine || my_reaction_count < 3),
                                            button,
                                        )
                                        .clicked()
                                    {
                                        reaction_actions.push((post_id, reaction.to_owned()));
                                    }
                                }
                            });
                            if token.is_some() && my_reaction_count >= 3 {
                                ui.label(
                                    RichText::new("Вы выбрали максимум три реакции. Нажмите на выбранную, чтобы убрать её.")
                                        .small()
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

        for (notification_id, reaction) in reaction_actions {
            self.toggle_reaction(token, notification_id, &reaction);
        }
        if self.reaction_error {
            ui.label(
                RichText::new("Не удалось сохранить реакцию. Попробуйте ещё раз.")
                    .small()
                    .color(Color32::from_rgb(246, 157, 164)),
            );
        }

        if self.loading_older {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Загружаем архив…").color(palette_dim()));
            });
        } else if self.has_more && ui.button("Показать более ранние записи").clicked()
        {
            self.load_older(token);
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

fn replace_brand_emoji_fallbacks(text: &str) -> String {
    [
        (":vm_wave:", "👋"),
        (":vm_mic:", "🎤"),
        (":vm_mix:", "🎚️"),
        (":vm_hype:", "🔊"),
        (":vm_heart:", "💜"),
    ]
    .into_iter()
    .fold(text.to_owned(), |text, (code, fallback)| {
        text.replace(code, fallback)
    })
}

fn expand_brand_emoji_images(text: &str) -> String {
    ["wave", "mic", "mix", "hype", "heart"]
        .into_iter()
        .fold(text.to_owned(), |text, name| {
            let code = format!(":vm_{name}:");
            let image = format!(
                "![vm_{name}](https://waywardfucker.github.io/voice_mixer/assets/emojis/vm_{name}.png)"
            );
            text.replace(&code, &image)
        })
}

/// Removes format characters that ab_glyph cannot shape and keycap marks that
/// would otherwise turn into missing-glyph boxes. Emoji codepoints themselves
/// are kept intact and rendered by the bundled Noto Emoji fallback font.
fn normalize_emoji_text(text: &str) -> String {
    text.chars()
        .filter(|character| {
            !matches!(
                *character,
                '\u{fe0e}' | '\u{fe0f}' | '\u{200d}' | '\u{20e3}'
            )
        })
        .collect::<String>()
}

fn fetch_page(url: &str, token: Option<&str>) -> Result<PageResponse, ()> {
    let response = crate::net::request_with_retry(|| {
        let mut request = crate::net::agent()
            .get(url)
            .set("User-Agent", "Voice-Mixer")
            .set("Accept", "application/json")
            .timeout(Duration::from_secs(10));
        if let Some(token) = token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        request.call()
    })
    .map_err(|_| ())?;
    let text = response.into_string().map_err(|_| ())?;
    serde_json::from_str(&text).map_err(|_| ())
}

fn post_reaction(url: &str, token: &str, reaction: &str) -> Result<Vec<ReactionCount>, ()> {
    let body = serde_json::json!({ "reaction": reaction }).to_string();
    let response = crate::net::request_with_retry(|| {
        crate::net::agent()
            .post(url)
            .set("User-Agent", "Voice-Mixer")
            .set("Content-Type", "application/json")
            .set("Authorization", &format!("Bearer {token}"))
            .timeout(Duration::from_secs(10))
            .send_string(&body)
    })
    .map_err(|_| ())?;
    let body = response.into_string().map_err(|_| ())?;
    serde_json::from_str::<ReactionResponse>(&body)
        .map(|response| response.reactions)
        .map_err(|_| ())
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

        let page = fetch_page(&format!("http://{address}/api/notifications"), None).unwrap();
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
    fn emoji_codepoints_are_preserved_while_unshapeable_format_characters_are_removed() {
        assert_eq!(
            normalize_emoji_text("🎙️ кофе 🙂 ☕ 👨‍👩‍👧‍👦 1️⃣"),
            "🎙 кофе 🙂 ☕ 👨👩👧👦 1"
        );
    }

    #[test]
    fn brand_emoji_shortcodes_have_reader_images_and_fallbacks() {
        assert_eq!(
            replace_brand_emoji_fallbacks("Привет :vm_wave: :vm_mix: :vm_heart:"),
            "Привет 👋 🎚️ 💜"
        );
        let body = expand_brand_emoji_images("Звук :vm_mic: и :vm_hype:");
        assert!(body.contains(
            "![vm_mic](https://waywardfucker.github.io/voice_mixer/assets/emojis/vm_mic.png)"
        ));
        assert!(body.contains(
            "![vm_hype](https://waywardfucker.github.io/voice_mixer/assets/emojis/vm_hype.png)"
        ));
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
