use eframe::egui::{self, Color32, RichText};
use serde::Deserialize;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const API: &str = "https://waywardfucker.waywardfckr.workers.dev/api";
const FILE_LIMIT: usize = 1024 * 1024;
const FILES_LIMIT: usize = 4;

#[derive(Clone, Deserialize)]
struct Ticket {
    id: i64,
    subject: String,
    kind: String,
    state: String,
    updated_at: i64,
    #[serde(default)]
    message_count: i64,
}

#[derive(Clone, Deserialize)]
struct Attachment {
    id: i64,
    name: String,
    media_type: String,
    size: usize,
}

#[derive(Clone, Deserialize)]
struct Message {
    sender_type: String,
    sender_login: String,
    body: String,
    created_at: i64,
    #[serde(default)]
    attachments: Vec<Attachment>,
}

#[derive(Deserialize)]
struct TicketList {
    tickets: Vec<Ticket>,
}

#[derive(Deserialize)]
struct TicketDetail {
    ticket: Ticket,
    messages: Vec<Message>,
}

struct PickedFile {
    name: String,
    media_type: String,
    bytes: Vec<u8>,
}

enum ResultData {
    List(Vec<Ticket>),
    Detail(TicketDetail),
    Sent,
    Download(String, Vec<u8>),
    Error(String),
}

struct Pending {
    rx: Receiver<ResultData>,
}

pub struct SupportCenter {
    tickets: Vec<Ticket>,
    messages: Vec<Message>,
    selected: Option<i64>,
    subject: String,
    body: String,
    kind: String,
    files: Vec<PickedFile>,
    reply: String,
    pending: Option<Pending>,
    loaded_token: Option<String>,
    loading: bool,
    notice: String,
    error: String,
}

impl Default for SupportCenter {
    fn default() -> Self {
        Self {
            tickets: Vec::new(),
            messages: Vec::new(),
            selected: None,
            subject: String::new(),
            body: String::new(),
            kind: "bug".into(),
            files: Vec::new(),
            reply: String::new(),
            pending: None,
            loaded_token: None,
            loading: false,
            notice: String::new(),
            error: String::new(),
        }
    }
}

impl SupportCenter {
    pub fn poll(&mut self, ctx: &egui::Context, token: Option<&str>) {
        let Some(token) = token.filter(|token| !token.is_empty()) else {
            return;
        };
        if self.loaded_token.as_deref() != Some(token) && !self.loading {
            self.loaded_token = Some(token.to_owned());
            self.fetch_list(token.to_owned());
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending.rx.try_recv() {
            Ok(ResultData::List(tickets)) => {
                self.tickets = tickets;
                self.loading = false;
                ctx.request_repaint();
            }
            Ok(ResultData::Detail(detail)) => {
                self.selected = Some(detail.ticket.id);
                self.messages = detail.messages;
                self.loading = false;
                ctx.request_repaint();
            }
            Ok(ResultData::Sent) => {
                self.loading = false;
                self.files.clear();
                self.reply.clear();
                self.body.clear();
                self.subject.clear();
                self.notice = "Сообщение отправлено".into();
                if let Some(id) = self.selected {
                    self.fetch_ticket(token.to_owned(), id);
                } else {
                    self.fetch_list(token.to_owned());
                }
                ctx.request_repaint();
            }
            Ok(ResultData::Download(name, bytes)) => {
                self.loading = false;
                let path = rfd::FileDialog::new().set_file_name(&name).save_file();
                if let Some(path) = path {
                    match fs::write(path, bytes) {
                        Ok(()) => self.notice = format!("Файл сохранён: {name}"),
                        Err(_) => self.error = "Не удалось сохранить файл".into(),
                    }
                }
                ctx.request_repaint();
            }
            Ok(ResultData::Error(message)) => {
                self.loading = false;
                self.error = message;
                ctx.request_repaint();
            }
            Err(TryRecvError::Disconnected) => {
                self.loading = false;
                self.error = "Не удалось завершить запрос".into();
            }
            Err(TryRecvError::Empty) => {
                self.pending = Some(pending);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, token: Option<&str>) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Поддержка проекта").size(25.0).strong());
                ui.label(
                    RichText::new("Обращения и ответы разработчика")
                        .small()
                        .color(Color32::from_gray(150)),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Новое обращение").clicked() {
                    self.selected = None;
                    self.messages.clear();
                }
                if ui.button("Обновить").clicked() {
                    if let Some(token) = token {
                        self.fetch_list(token.to_owned());
                    }
                }
            });
        });
        ui.add_space(10.0);
        if token.is_none() {
            ui.label("Войдите через GitHub, чтобы отправить обращение и вложения.");
            return;
        }
        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &self.error);
        }
        if !self.notice.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_GREEN, &self.notice);
        }
        let mut ticket_to_open = None;
        let mut attachment_to_download = None;
        ui.columns(2, |columns| {
            columns[0].group(|ui| {
                ui.label(RichText::new("Мои обращения").strong());
                egui::ScrollArea::vertical()
                    .id_salt("support_tickets_scroll")
                    .max_height(520.0)
                    .show(ui, |ui| {
                    for ticket in &self.tickets {
                        let selected = self.selected == Some(ticket.id);
                        let title = format!("{}\n{} · {} сообщения · {} · {}", ticket.subject, ticket.message_count, kind_label(&ticket.kind), state_label(&ticket.state), format_time(ticket.updated_at));
                        if ui.selectable_label(selected, title).clicked() {
                            ticket_to_open = Some(ticket.id);
                        }
                    }
                    if self.tickets.is_empty() && !self.loading { ui.label("Пока нет обращений."); }
                });
            });
            columns[1].group(|ui| {
                if self.selected.is_some() {
                    ui.label(RichText::new("Переписка").strong());
                    egui::ScrollArea::vertical()
                        .id_salt("support_messages_scroll")
                        .max_height(360.0)
                        .show(ui, |ui| {
                        for message in &self.messages {
                            ui.separator();
                            ui.horizontal(|ui| {
                                let sender = if message.sender_type == "admin" { "Разработчик" } else { &message.sender_login };
                                ui.label(RichText::new(sender).strong());
                                ui.label(RichText::new(format_time(message.created_at)).small().weak());
                            });
                            ui.label(&message.body);
                            for attachment in &message.attachments {
                                let label = format!("Файл · {} · {} · {}", attachment.name, attachment.media_type, format_size(attachment.size));
                                if ui.link(label).clicked() {
                                    attachment_to_download = Some(attachment.id);
                                }
                            }
                        }
                    });
                    ui.add(egui::TextEdit::multiline(&mut self.reply).hint_text("Напишите ответ…").desired_rows(3));
                    self.file_controls(ui);
                    if ui.add_enabled(!self.loading && !self.reply.trim().is_empty(), egui::Button::new("Отправить ответ")).clicked() {
                        if let Some(token) = token { self.send(token.to_owned(), false); }
                    }
                } else {
                    ui.label(RichText::new("Новое обращение").strong());
                    ui.add(egui::TextEdit::singleline(&mut self.subject).hint_text("Тема обращения"));
                    egui::ComboBox::from_label("Тип обращения").selected_text(kind_label(&self.kind)).show_ui(ui, |ui| {
                        for (key, label) in [("bug", "Ошибка"), ("question", "Вопрос"), ("idea", "Предложение"), ("other", "Другое")] {
                            ui.selectable_value(&mut self.kind, key.into(), label);
                        }
                    });
                    ui.add(egui::TextEdit::multiline(&mut self.body).hint_text("Опишите, что произошло. Не прикладывайте пароли или личные данные.").desired_rows(7));
                    self.file_controls(ui);
                    if ui.add_enabled(!self.loading && !self.subject.trim().is_empty() && !self.body.trim().is_empty(), egui::Button::new("Отправить обращение")).clicked() {
                        if let Some(token) = token { self.send(token.to_owned(), true); }
                    }
                }
            });
        });
        if let (Some(token), Some(id)) = (token, ticket_to_open) {
            self.fetch_ticket(token.to_owned(), id);
        }
        if let (Some(token), Some(id), Some(ticket_id)) =
            (token, attachment_to_download, self.selected)
        {
            self.download(token.to_owned(), ticket_id, id);
        }
        if self.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Загружаю…");
            });
        }
    }

    fn file_controls(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.files.len() < FILES_LIMIT && !self.loading,
                egui::Button::new("Прикрепить файлы или скриншоты"),
            )
            .clicked()
        {
            if let Some(paths) = rfd::FileDialog::new().pick_files() {
                for path in paths {
                    self.add_file(path);
                }
            }
        }
        ui.label(
            RichText::new("PNG, JPEG, WebP, GIF, PDF или TXT. До 1 МБ на файл, не более четырёх.")
                .small()
                .weak(),
        );
        let mut remove = None;
        for (i, file) in self.files.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "Файл · {} · {}",
                    file.name,
                    format_size(file.bytes.len())
                ));
                if ui.small_button("Убрать").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(index) = remove {
            self.files.remove(index);
        }
    }

    fn add_file(&mut self, path: PathBuf) {
        if self.files.len() >= FILES_LIMIT {
            self.error = "Можно приложить не более четырёх файлов".into();
            return;
        }
        let Ok(bytes) = fs::read(&path) else {
            self.error = "Не удалось прочитать файл".into();
            return;
        };
        if bytes.is_empty() || bytes.len() > FILE_LIMIT {
            self.error = "Каждый файл должен быть меньше 1 МБ".into();
            return;
        }
        let name = path
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("attachment")
            .to_owned();
        let media_type = mime_for(&name);
        if !matches!(
            media_type,
            "image/png"
                | "image/jpeg"
                | "image/webp"
                | "image/gif"
                | "application/pdf"
                | "text/plain"
        ) {
            self.error = "Тип файла не поддерживается. Выберите изображение, PDF или TXT.".into();
            return;
        }
        self.error.clear();
        self.files.push(PickedFile {
            name,
            media_type: media_type.into(),
            bytes,
        });
    }

    fn fetch_list(&mut self, token: String) {
        self.spawn(token, move |token| {
            let response = get_json::<TicketList>(&format!("{API}/tickets?state=all"), &token)?;
            Ok(ResultData::List(response.tickets))
        });
    }
    fn fetch_ticket(&mut self, token: String, id: i64) {
        self.spawn(token, move |token| {
            get_json::<TicketDetail>(&format!("{API}/tickets/{id}"), &token).map(ResultData::Detail)
        });
    }
    fn send(&mut self, token: String, create: bool) {
        let url = if create {
            format!("{API}/tickets")
        } else {
            format!(
                "{API}/tickets/{}/messages",
                self.selected.unwrap_or_default()
            )
        };
        let mut fields = vec![(
            "body".to_owned(),
            if create {
                self.body.clone()
            } else {
                self.reply.clone()
            },
        )];
        if create {
            fields.push(("subject".into(), self.subject.clone()));
            fields.push(("kind".into(), self.kind.clone()));
        }
        let files: Vec<_> = self
            .files
            .iter()
            .map(|f| (f.name.clone(), f.media_type.clone(), f.bytes.clone()))
            .collect();
        self.spawn(token, move |token| {
            post_multipart(&url, &token, &fields, &files)?;
            Ok(ResultData::Sent)
        });
    }
    fn download(&mut self, token: String, ticket_id: i64, attachment_id: i64) {
        self.spawn(token, move |token| {
            let url = format!("{API}/tickets/{ticket_id}/attachments/{attachment_id}");
            let response = http_get(&url, &token)?;
            let name = response
                .header("content-disposition")
                .and_then(parse_filename)
                .unwrap_or_else(|| "attachment".into());
            let mut bytes = Vec::new();
            response
                .into_reader()
                .read_to_end(&mut bytes)
                .map_err(|_| "Не удалось прочитать файл".to_owned())?;
            Ok(ResultData::Download(name, bytes))
        });
    }
    fn spawn(
        &mut self,
        token: String,
        action: impl FnOnce(String) -> Result<ResultData, String> + Send + 'static,
    ) {
        if self.loading {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.loading = true;
        self.error.clear();
        self.notice.clear();
        if thread::Builder::new()
            .name("support-request".into())
            .spawn(move || {
                let result = action(token).unwrap_or_else(ResultData::Error);
                let _ = tx.send(result);
            })
            .is_ok()
        {
            self.pending = Some(Pending { rx });
        } else {
            self.loading = false;
            self.error = "Не удалось запустить запрос".into();
        }
    }
}

fn http_get(url: &str, token: &str) -> Result<ureq::Response, String> {
    crate::net::request_with_retry(|| {
        crate::net::agent()
            .get(url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("User-Agent", "Voice-Mixer")
            .timeout(std::time::Duration::from_secs(30))
            .call()
    })
    .map_err(http_error)
}
fn get_json<T: for<'de> Deserialize<'de>>(url: &str, token: &str) -> Result<T, String> {
    let response = http_get(url, token)?;
    let body = response
        .into_string()
        .map_err(|_| "Сервер вернул некорректный ответ".to_owned())?;
    serde_json::from_str(&body).map_err(|_| "Сервер вернул некорректный ответ".into())
}
fn post_multipart(
    url: &str,
    token: &str,
    fields: &[(String, String)],
    files: &[(String, String, Vec<u8>)],
) -> Result<(), String> {
    let boundary = format!(
        "VoiceMixer{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                safe_field(name),
                value
            )
            .as_bytes(),
        );
    }
    for (name, media_type, data) in files {
        let filename = safe_filename(name);
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: {media_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    crate::net::request_with_retry(|| {
        crate::net::agent()
            .post(url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("User-Agent", "Voice-Mixer")
            .set(
                "Content-Type",
                &format!("multipart/form-data; boundary={boundary}"),
            )
            .timeout(std::time::Duration::from_secs(60))
            .send_bytes(&body)
    })
    .map_err(http_error)?;
    Ok(())
}
fn http_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => {
            let text = response.into_string().unwrap_or_default();
            let reason = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("error")?.as_str().map(str::to_owned))
                .unwrap_or_default();
            match reason.as_str() {
                "file_too_large" => "Файл превышает допустимый размер".into(),
                "unsupported_file_type" => "Этот тип файла не поддерживается".into(),
                "unauthorized" => "Сессия истекла. Перезапустите вход через GitHub".into(),
                _ => format!("Сервер поддержки ответил с ошибкой {code}"),
            }
        }
        _ => "Не удалось подключиться к серверу поддержки".into(),
    }
}
fn safe_field(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}
fn safe_filename(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("attachment");
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(100)
        .collect();
    if name.is_empty() {
        "attachment".into()
    } else {
        name
    }
}
fn parse_filename(header: &str) -> Option<String> {
    header
        .split("filename*=UTF-8''")
        .nth(1)
        .map(|s| url_decode(s.trim_matches('"')))
        .filter(|s| !s.is_empty())
}
fn url_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn mime_for(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}
fn state_label(state: &str) -> &'static str {
    match state {
        "open" => "Открыто",
        "in_progress" => "В работе",
        "resolved" => "Решено",
        _ => "Статус неизвестен",
    }
}
fn kind_label(kind: &str) -> &'static str {
    match kind {
        "bug" => "Ошибка",
        "question" => "Вопрос",
        "idea" => "Предложение",
        _ => "Другое",
    }
}
fn format_size(size: usize) -> String {
    if size >= 1024 * 1024 {
        format!("{:.1} МБ", size as f32 / 1_048_576.0)
    } else {
        format!("{} КБ", (size + 1023) / 1024)
    }
}
fn format_time(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|d| d.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}
