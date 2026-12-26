//! Автообновление через GitHub Releases: загрузка `voice-mixer.exe`, обязательная проверка
//! SHA-256 и замена файла с резервной копией. Перезапуск выполняется отдельно.

use eframe::egui;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const REPO: &str = "Waywardfucker/voice_mixer";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

const EXE_NAME: &str = "voice-mixer.exe";
const SUM_NAME: &str = "voice-mixer.exe.sha256";
const MAX_RELEASE_BYTES: usize = 1024 * 1024;
const MAX_SUM_BYTES: usize = 4096;
const MIN_EXE_BYTES: u64 = 1_000_000;
const MAX_EXE_BYTES: u64 = 256 * 1024 * 1024;
const METADATA_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REDIRECTS: usize = 3;

#[derive(Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub notes: String,
    pub url: String,
    pub size: u64,
    /// SHA-256 (hex). `Available` содержит только релизы с контрольной суммой.
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: u64,
}

impl DownloadProgress {
    pub fn percent(self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.downloaded as f64 / self.total as f64 * 100.0).clamp(0.0, 100.0) as f32
        }
    }
}

#[derive(Clone)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        version: String,
        progress: DownloadProgress,
    },
    /// Новая версия записана на диск, нужен перезапуск.
    Ready(String),
    Error(String),
}

pub struct Updater {
    inner: Mutex<Inner>,
}

struct Inner {
    state: State,
    // При неудачном откате не трогаем файлы повторной попыткой обновления.
    recovery_required: bool,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

impl Updater {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                state: State::Idle,
                recovery_required: false,
            }),
        })
    }

    pub fn get(&self) -> State {
        self.inner.lock().unwrap().state.clone()
    }

    fn set(&self, state: State, ctx: &egui::Context) {
        self.inner.lock().unwrap().state = state;
        ctx.request_repaint();
    }

    fn begin_check(&self) -> Option<State> {
        let mut inner = self.inner.lock().unwrap();
        if inner.recovery_required
            || matches!(
                inner.state,
                State::Checking | State::Downloading { .. } | State::Ready(_)
            )
        {
            return None;
        }
        Some(std::mem::replace(&mut inner.state, State::Checking))
    }

    fn begin_install(&self, rel: &Release) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.recovery_required
            || !matches!(&inner.state, State::Available(available) if available == rel)
        {
            return false;
        }
        inner.state = downloading(
            rel,
            DownloadProgress {
                downloaded: 0,
                total: rel.size,
            },
        );
        true
    }

    /// Проверка в отдельном потоке (кнопка «Проверить сейчас»).
    pub fn check(self: &Arc<Self>, ctx: egui::Context, auto: bool) {
        if self.begin_check().is_none() {
            return;
        }
        let me = Arc::clone(self);
        self.spawn(&ctx, move |ctx| me.run_check(ctx, auto, None));
    }

    /// Установка релиза, который всё ещё находится в состоянии `Available`.
    pub fn install(self: &Arc<Self>, ctx: egui::Context, rel: Release) {
        if !self.begin_install(&rel) {
            return;
        }
        let me = Arc::clone(self);
        self.spawn(&ctx, move |ctx| me.run_install(ctx, rel));
    }

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce(&egui::Context) + Send + 'static) {
        ctx.request_repaint();
        let worker_ctx = ctx.clone();
        if let Err(e) = std::thread::Builder::new().spawn(move || work(&worker_ctx)) {
            self.set(
                State::Error(format!("не удалось запустить поток обновления ({e})")),
                ctx,
            );
        }
    }

    /// Проверить и, если `auto`, сразу установить проверенный релиз.
    pub fn check_blocking(self: &Arc<Self>, ctx: &egui::Context, auto: bool) {
        if let Some(previous) = self.begin_check() {
            ctx.request_repaint();
            self.run_check(ctx, auto, Some(previous));
        }
    }

    fn run_check(&self, ctx: &egui::Context, auto: bool, previous: Option<State>) {
        self.finish_check(ctx, auto, previous, fetch_latest(), Self::run_install);
    }

    fn finish_check(
        &self,
        ctx: &egui::Context,
        auto: bool,
        previous: Option<State>,
        result: Result<Option<Release>, String>,
        install: impl FnOnce(&Self, &egui::Context, Release),
    ) {
        match result {
            Ok(Some(rel)) if auto => {
                // Не публикуем промежуточное `Available`: операция всё ещё занята.
                self.set(
                    downloading(
                        &rel,
                        DownloadProgress {
                            downloaded: 0,
                            total: rel.size,
                        },
                    ),
                    ctx,
                );
                install(self, ctx, rel);
            }
            Ok(Some(rel)) => self.set(State::Available(rel), ctx),
            Ok(None) => self.set(State::UpToDate, ctx),
            Err(e) if previous.is_none() => self.set(State::Error(e), ctx),
            Err(e) => {
                eprintln!("Voice Mixer: {e}");
                // The release build runs without a console. Keep only the latest error.
                let _ = fs::write(
                    crate::config::Config::path().with_file_name("update-error.log"),
                    &e,
                );
                self.set(previous.unwrap_or(State::Idle), ctx);
            }
        }
    }

    fn run_install(&self, ctx: &egui::Context, rel: Release) {
        match download_and_replace(&rel, |p| self.set(downloading(&rel, p), ctx)) {
            Ok(()) => self.set(State::Ready(rel.version), ctx),
            Err(e) => {
                let mut inner = self.inner.lock().unwrap();
                inner.recovery_required = e.recovery_required;
                inner.state = State::Error(e.message);
                drop(inner);
                ctx.request_repaint();
            }
        }
    }
}

fn downloading(rel: &Release, progress: DownloadProgress) -> State {
    State::Downloading {
        version: rel.version.clone(),
        progress,
    }
}

fn agent() -> Result<ureq::Agent, String> {
    let builder = crate::net::builder();
    #[cfg(windows)]
    let builder = {
        let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS: {e}"))?;
        builder.tls_connector(Arc::new(tls))
    };
    Ok(builder
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .user_agent(&format!("voice-mixer/{CURRENT}"))
        .build())
}

fn parse_version(tag: &str) -> Option<[u64; 3]> {
    let mut parts = tag.strip_prefix(['v', 'V']).unwrap_or(tag).split('.');
    let mut version = [0; 3];
    for number in &mut version {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn release_url(tag: &str, asset: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/{tag}/{asset}")
}

fn release_asset<'a>(rel: &'a GhRelease, name: &str) -> Result<Option<&'a GhAsset>, String> {
    let mut matches = rel.assets.iter().filter(|a| a.name == name);
    let Some(asset) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(format!("в релизе несколько файлов с именем {name}"));
    }
    if asset.browser_download_url != release_url(&rel.tag_name, name) {
        return Err(format!("недопустимая ссылка на {name} в релизе"));
    }
    Ok(Some(asset))
}

fn parse_sidecar(bytes: &[u8]) -> Result<String, String> {
    let invalid = || format!("неверный формат контрольной суммы в {SUM_NAME}");
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let mut fields = text.split_whitespace();
    let hash = fields
        .next()
        .filter(|s| valid_sha256(s))
        .ok_or_else(&invalid)?;
    if let Some(name) = fields.next() {
        if name.strip_prefix('*').unwrap_or(name) != EXE_NAME || fields.next().is_some() {
            return Err(invalid());
        }
    }
    Ok(hash.to_ascii_lowercase())
}

fn release_checksum(
    rel: &GhRelease,
    exe: &GhAsset,
    load_sidecar: impl FnOnce(&GhAsset) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    let digest = exe
        .digest
        .as_deref()
        .map(|digest| {
            digest
                .strip_prefix("sha256:")
                .filter(|s| valid_sha256(s))
                .map(str::to_ascii_lowercase)
                .ok_or("GitHub вернул некорректную контрольную сумму SHA-256")
        })
        .transpose()?;
    if let Some(sidecar) = release_asset(rel, SUM_NAME)? {
        match load_sidecar(sidecar).and_then(|bytes| parse_sidecar(&bytes)) {
            Ok(checksum) => {
                if digest.as_ref().is_some_and(|digest| digest != &checksum) {
                    return Err("Контрольные суммы GitHub и файла SHA-256 не совпадают".into());
                }
                return Ok(checksum);
            }
            Err(error) if digest.is_some() => {
                eprintln!("Voice Mixer: не удалось проверить sidecar {SUM_NAME}: {error}; используется digest GitHub");
                return Ok(digest.unwrap());
            }
            Err(error) => return Err(error),
        }
    }
    digest.ok_or_else(|| "в релизе нет контрольной суммы SHA-256, установка отключена".into())
}

fn select_release(
    rel: GhRelease,
    current: &str,
    load_sidecar: impl FnOnce(&GhAsset) -> Result<Vec<u8>, String>,
) -> Result<Option<Release>, String> {
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    let candidate =
        parse_version(&rel.tag_name).ok_or("недопустимая версия в теге релиза GitHub")?;
    let current = parse_version(current).ok_or("не удалось разобрать текущую версию программы")?;
    if candidate <= current {
        return Ok(None);
    }
    let exe = release_asset(&rel, EXE_NAME)?.ok_or("в релизе нет файла voice-mixer.exe")?;
    if !(MIN_EXE_BYTES..=MAX_EXE_BYTES).contains(&exe.size) {
        return Err(format!("недопустимый размер {EXE_NAME}: {} байт", exe.size));
    }
    let sha256 = release_checksum(&rel, exe, load_sidecar)?;
    let notes = rel.body.as_deref().unwrap_or_default();
    let mut chars = notes.chars();
    let mut excerpt: String = chars.by_ref().take(900).collect();
    if chars.next().is_some() {
        excerpt.push('…');
    }
    Ok(Some(Release {
        version: rel
            .tag_name
            .strip_prefix(['v', 'V'])
            .unwrap_or(&rel.tag_name)
            .to_owned(),
        page: format!("https://github.com/{REPO}/releases/tag/{}", rel.tag_name),
        notes: excerpt,
        url: exe.browser_download_url.clone(),
        size: exe.size,
        sha256: Some(sha256),
    }))
}

fn content_length(resp: &ureq::Response) -> Result<Option<u64>, String> {
    resp.header("Content-Length")
        .map(|s| {
            s.parse()
                .map_err(|_| "некорректный заголовок Content-Length".into())
        })
        .transpose()
}

fn read_limited(reader: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("не удалось прочитать ответ ({e})"))?;
    if bytes.len() > limit {
        return Err(format!("ответ превышает допустимые {limit} байт"));
    }
    Ok(bytes)
}

fn limited_response(resp: ureq::Response, limit: usize) -> Result<Vec<u8>, String> {
    if content_length(&resp)?.is_some_and(|n| n > limit as u64) {
        return Err(format!("ответ превышает допустимые {limit} байт"));
    }
    read_limited(resp.into_reader(), limit)
}

fn require_ok(resp: ureq::Response) -> Result<ureq::Response, String> {
    if resp.status() != 200 {
        return Err(format!("неожиданный HTTP-статус {}", resp.status()));
    }
    Ok(resp)
}

fn is_asset_redirect(url: &str) -> bool {
    // Только известные HTTPS-хосты GitHub, без credentials, портов или неоднозначных URL.
    (url.starts_with("https://release-assets.githubusercontent.com/")
        || url.starts_with("https://objects.githubusercontent.com/"))
        && !url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
}

/// `url` уже проверен как канонический адрес файла конкретного релиза.
fn get_asset(agent: &ureq::Agent, url: &str, timeout: Duration) -> Result<ureq::Response, String> {
    let deadline = Instant::now() + timeout;
    let mut url = url.to_owned();
    for hop in 0..=MAX_REDIRECTS {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("истекло время загрузки".into());
        }
        let resp = crate::net::request_with_retry(|| {
            agent
                .get(&url)
                .set("Accept-Encoding", "identity")
                .timeout(remaining)
                .call()
        })
        .map_err(request_error)?;
        if !matches!(resp.status(), 301 | 302 | 303 | 307 | 308) {
            return require_ok(resp);
        }
        if hop == MAX_REDIRECTS {
            break;
        }
        url = resp
            .header("Location")
            .filter(|url| is_asset_redirect(url))
            .ok_or("недопустимый адрес перенаправления при загрузке с GitHub")?
            .to_owned();
    }
    Err("слишком много перенаправлений при загрузке с GitHub".into())
}

fn request_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(429, _) => "GitHub ограничил число запросов. Попробуйте позже".into(),
        ureq::Error::Status(403, response)
            if response.header("X-RateLimit-Remaining") == Some("0")
                || response.header("Retry-After").is_some() =>
        {
            "Исчерпан лимит запросов GitHub. Попробуйте позже".into()
        }
        ureq::Error::Status(status, _) => format!("GitHub вернул HTTP {status}"),
        // Не публикуем временную подписанную ссылку из сообщения транспорта.
        ureq::Error::Transport(t) => {
            format!(
                "Не удалось связаться с GitHub. Проверьте подключение к интернету ({:?})",
                t.kind()
            )
        }
    }
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let agent = agent()?;
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let response = crate::net::request_with_retry(|| {
        agent
            .get(&url)
            .set("Accept", "application/vnd.github+json")
            .timeout(METADATA_TIMEOUT)
            .call()
    })
    .map_err(|e| format!("не удалось проверить обновления: {}", request_error(e)))?;
    let bytes = limited_response(require_ok(response)?, MAX_RELEASE_BYTES)?;
    let rel: GhRelease =
        serde_json::from_slice(&bytes).map_err(|e| format!("непонятный ответ GitHub ({e})"))?;
    select_release(rel, CURRENT, |asset| {
        get_asset(&agent, &asset.browser_download_url, METADATA_TIMEOUT)
            .and_then(|resp| limited_response(resp, MAX_SUM_BYTES))
            .map_err(|e| format!("не удалось загрузить {SUM_NAME}: {e}"))
    })
}

fn copy_verified(
    reader: impl Read,
    mut writer: impl Write,
    size: u64,
    want_sha: &str,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<(), String> {
    if !(MIN_EXE_BYTES..=MAX_EXE_BYTES).contains(&size) || !valid_sha256(want_sha) {
        return Err("недопустимый размер или контрольная сумма обновления".into());
    }
    let mut reader = reader.take(size + 1);
    let mut head = vec![0; 64];
    reader
        .read_exact(&mut head)
        .map_err(|e| format!("обрыв загрузки ({e})"))?;
    if &head[..2] != b"MZ" {
        return Err("у скачанного файла нет сигнатуры MZ".into());
    }
    let pe = u32::from_le_bytes(head[60..64].try_into().unwrap()) as usize;
    let invalid = || "скачанный файл не является поддерживаемым Windows EXE (PE)".to_owned();
    if !(64..=64 * 1024).contains(&pe) || pe as u64 + 26 > size {
        return Err(invalid());
    }
    head.resize(pe + 26, 0);
    reader
        .read_exact(&mut head[64..])
        .map_err(|e| format!("обрыв загрузки ({e})"))?;
    let word = |offset: usize| u16::from_le_bytes([head[pe + offset], head[pe + offset + 1]]);
    let sections = word(6);
    let optional_size = word(20);
    let characteristics = word(22);
    let architecture_ok = match std::env::consts::ARCH {
        "x86_64" => (word(4), word(24)) == (0x8664, 0x20b),
        "x86" => (word(4), word(24)) == (0x14c, 0x10b),
        "aarch64" => (word(4), word(24)) == (0xaa64, 0x20b),
        _ => false,
    };
    if &head[pe..pe + 4] != b"PE\0\0"
        || !architecture_ok
        || !(1..=96).contains(&sections)
        || optional_size < 96
        || characteristics & 0x2002 != 0x0002
        || pe as u64 + 24 + u64::from(optional_size) + 40 * u64::from(sections) > size
    {
        return Err(invalid());
    }
    let header_end = pe + 24 + usize::from(optional_size) + 40 * usize::from(sections);
    let already_read = head.len();
    head.resize(header_end, 0);
    reader
        .read_exact(&mut head[already_read..])
        .map_err(|e| format!("обрыв загрузки ({e})"))?;
    let dword = |offset: usize| u32::from_le_bytes(head[offset..offset + 4].try_into().unwrap());
    let entry = dword(pe + 40);
    let image_size = dword(pe + 80);
    let header_size = dword(pe + 84);
    let section_table = pe + 24 + usize::from(optional_size);
    let mut entry_is_mapped = false;
    for section in (section_table..header_end).step_by(40) {
        let virtual_start = dword(section + 12);
        let raw_size = dword(section + 16);
        let raw_start = dword(section + 20);
        if raw_size != 0
            && (raw_start < header_size || u64::from(raw_start) + u64::from(raw_size) > size)
        {
            return Err(invalid());
        }
        entry_is_mapped |= dword(section + 36) & 0x2000_0000 != 0
            && entry
                .checked_sub(virtual_start)
                .is_some_and(|offset| offset < raw_size);
    }
    let section_alignment = dword(pe + 56);
    let file_alignment = dword(pe + 60);
    let subsystem = u16::from_le_bytes([head[pe + 92], head[pe + 93]]);
    if u64::from(header_size) < header_end as u64
        || u64::from(header_size) > size
        || !matches!(subsystem, 2 | 3)
        || !section_alignment.is_power_of_two()
        || !file_alignment.is_power_of_two()
        || !(512..=65_536).contains(&file_alignment)
        || section_alignment < file_alignment
        || (section_alignment < 4096 && section_alignment != file_alignment)
        || header_size % file_alignment != 0
        || image_size % section_alignment != 0
        || entry == 0
        || entry >= image_size
        || !entry_is_mapped
    {
        return Err(invalid());
    }
    let mut hasher = Sha256::new();
    hasher.update(&head);
    writer
        .write_all(&head)
        .map_err(|e| format!("ошибка записи обновления ({e})"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut got = head.len() as u64;
    progress(DownloadProgress {
        downloaded: got,
        total: size,
    });
    let mut last_pct = 0.0_f32;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("обрыв загрузки ({e})"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > size {
            return Err(format!("скачанный файл превышает заявленные {size} байт"));
        }
        hasher.update(&buf[..n]);
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("ошибка записи обновления ({e})"))?;
        let pct = (got as f64 / size as f64 * 100.0).min(99.0) as f32;
        if got < size && pct - last_pct >= 1.0 {
            last_pct = pct;
            progress(DownloadProgress {
                downloaded: got,
                total: size,
            });
        }
    }
    if got != size {
        return Err(format!("размер файла не совпал ({got} вместо {size} байт)"));
    }
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(want_sha) {
        return Err("контрольная сумма не совпала, обновление отклонено".into());
    }
    writer
        .flush()
        .map_err(|e| format!("ошибка записи обновления ({e})"))?;
    progress(DownloadProgress {
        downloaded: size,
        total: size,
    });
    Ok(())
}

#[derive(Debug)]
struct InstallError {
    message: String,
    recovery_required: bool,
}

impl From<String> for InstallError {
    fn from(message: String) -> Self {
        Self {
            message,
            recovery_required: false,
        }
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn replace_exe(
    exe: &Path,
    staged: &Path,
    backup: &Path,
    mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<(), InstallError> {
    rename(exe, backup).map_err(|e| format!("не удалось сохранить текущую версию ({e})"))?;
    if let Err(install) = rename(staged, exe) {
        return match rename(backup, exe) {
            Ok(()) => Err(format!("не удалось поставить новый файл ({install}); прежняя версия восстановлена").into()),
            Err(rollback) => Err(InstallError {
                message: format!(
                    "не удалось поставить новый файл ({install}); откат также не удался ({rollback}). \
                     Резервная копия: {}. Новый файл: {}. Восстановите резервную копию как {} перед перезапуском.",
                    backup.display(), staged.display(), exe.display()
                ),
                recovery_required: true,
            }),
        };
    }
    Ok(())
}

fn download_and_replace(
    rel: &Release,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<(), InstallError> {
    let want_sha = rel
        .sha256
        .as_deref()
        .filter(|s| valid_sha256(s))
        .ok_or_else(|| "у обновления нет корректной контрольной суммы SHA-256".to_owned())?;
    if !(MIN_EXE_BYTES..=MAX_EXE_BYTES).contains(&rel.size) {
        return Err(format!("недопустимый размер обновления: {} байт", rel.size).into());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("не удалось определить путь программы ({e})"))?;
    if exe.ancestors().skip(1).any(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("target"))
    }) {
        return Err(
            "это сборка для разработки (папка target), обновление отключено"
                .to_owned()
                .into(),
        );
    }
    let staged = exe.with_extension("exe.new");
    let backup = exe.with_extension("exe.old");

    let resp = get_asset(&agent()?, &rel.url, DOWNLOAD_TIMEOUT)
        .map_err(|e| format!("не удалось скачать обновление: {e}"))?;
    if let Some(n) = content_length(&resp)? {
        if n != rel.size {
            return Err(format!("размер загрузки не совпал ({n} вместо {} байт)", rel.size).into());
        }
    }
    // Не перезаписываем чужой или оставшийся после сбоя файл.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(|e| format!("не удалось создать файл {} ({e})", staged.display()))?;
    let verified = copy_verified(
        resp.into_reader(),
        &mut file,
        rel.size,
        want_sha,
        &mut progress,
    )
    .and_then(|()| {
        file.sync_all()
            .map_err(|e| format!("не удалось сохранить обновление на диск ({e})"))
    });
    drop(file);

    let result = (|| -> Result<(), InstallError> {
        verified?;
        // Если основной файл отсутствует, прежняя копия может быть нужна для восстановления.
        if !exe.is_file() {
            return Err(InstallError {
                message: format!(
                    "текущий файл {} недоступен. Проверьте резервную копию {} перед перезапуском.",
                    exe.display(),
                    backup.display()
                ),
                recovery_required: true,
            });
        }
        // Удаляем предыдущую копию только после полной проверки нового файла.
        remove_if_exists(&backup).map_err(|e| {
            format!(
                "не удалось удалить прежнюю резервную копию {} ({e})",
                backup.display()
            )
        })?;
        replace_exe(&exe, &staged, &backup, |from, to| fs::rename(from, to))
    })();
    match result {
        Ok(()) => Ok(()),
        Err(mut e) => {
            if !e.recovery_required {
                if let Err(cleanup) = remove_if_exists(&staged) {
                    e.message.push_str(&format!(
                        "; не удалось удалить {} ({cleanup})",
                        staged.display()
                    ));
                }
            }
            Err(e)
        }
    }
}

/// Удалить остатки прошлых обновлений (`.old`, `.new`). Вызывается при запуске.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        // Если замена прервалась между переименованиями, не удаляем резервную копию.
        if exe.is_file()
            && !exe.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("old") || ext.eq_ignore_ascii_case("new")
            })
        {
            let _ = remove_if_exists(&exe.with_extension("exe.old"));
            let _ = remove_if_exists(&exe.with_extension("exe.new"));
        }
    }
}

/// Запустить новую копию программы; она подождёт, пока закроется эта (флаг `--after-update`).
pub fn restart(minimized: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    restart_command(exe, minimized)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("не удалось запустить новую версию ({e})"))
}

fn restart_command(exe: std::path::PathBuf, minimized: bool) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--after-update");
    if minimized {
        cmd.arg("--minimized");
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_child_receives_post_update_flag_and_optional_minimized_flag() {
        let normal = restart_command("voice-mixer.exe".into(), false);
        let normal_args: Vec<_> = normal.get_args().map(|arg| arg.to_string_lossy()).collect();
        assert_eq!(normal_args, ["--after-update"]);

        let minimized = restart_command("voice-mixer.exe".into(), true);
        let minimized_args: Vec<_> = minimized
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect();
        assert_eq!(minimized_args, ["--after-update", "--minimized"]);
    }

    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn gh_release() -> GhRelease {
        GhRelease {
            tag_name: "v1.2.10".into(),
            body: Some("я".repeat(901)),
            draft: false,
            prerelease: false,
            assets: vec![GhAsset {
                name: EXE_NAME.into(),
                browser_download_url: release_url("v1.2.10", EXE_NAME),
                size: 2_000_000,
                digest: Some(format!("sha256:{}", HASH.to_ascii_uppercase())),
            }],
        }
    }

    #[test]
    fn manual_check_starts_download_only_in_auto_mode() {
        let release = select_release(gh_release(), "1.2.9", |_| unreachable!())
            .unwrap()
            .unwrap();
        for auto in [false, true] {
            let updater = Updater::new();
            let ctx = egui::Context::default();
            assert!(updater.begin_check().is_some());
            let mut started = false;
            updater.finish_check(&ctx, auto, None, Ok(Some(release.clone())), |updater, _, candidate| {
                started = true;
                assert!(candidate == release);
                assert!(matches!(updater.get(), State::Downloading { progress, .. } if progress.downloaded == 0 && progress.total == release.size));
                assert!(updater.begin_check().is_none());
            });
            assert_eq!(started, auto);
            if !auto {
                assert!(
                    matches!(updater.get(), State::Available(candidate) if candidate == release)
                );
            }
        }
    }

    #[test]
    fn selects_only_a_newer_stable_release() {
        let rel = select_release(gh_release(), "1.2.9", |_| panic!("digest must suffice"))
            .unwrap()
            .unwrap();
        assert_eq!(rel.version, "1.2.10");
        assert_eq!(rel.sha256.as_deref(), Some(HASH));
        assert_eq!(rel.notes.chars().count(), 901);
        assert!(rel.notes.ends_with('…'));
        assert!(select_release(gh_release(), "1.2.10", |_| unreachable!())
            .unwrap()
            .is_none());
        let mut rel = gh_release();
        rel.prerelease = true;
        rel.tag_name = "v10.0.0-beta.1".into();
        assert!(select_release(rel, "1.2.9", |_| unreachable!())
            .unwrap()
            .is_none());
        for malformed in [
            "1.2",
            "1.2.3-beta",
            "v1.2.3.4",
            "v1.2.+3",
            "v18446744073709551616.0.0",
        ] {
            assert_eq!(parse_version(malformed), None, "{malformed}");
        }
    }

    #[test]
    fn rejects_other_exes_wrong_urls_and_invalid_sizes() {
        let mut rel = gh_release();
        rel.assets[0].name = "other.exe".into();
        assert!(select_release(rel, "1.2.9", |_| unreachable!()).is_err());
        let mut rel = gh_release();
        rel.assets[0].browser_download_url = release_url("v1.2.9", EXE_NAME);
        assert!(select_release(rel, "1.2.9", |_| unreachable!()).is_err());
        for size in [0, MAX_EXE_BYTES + 1] {
            let mut rel = gh_release();
            rel.assets[0].size = size;
            assert!(select_release(rel, "1.2.9", |_| unreachable!()).is_err());
        }
    }

    #[test]
    fn checksum_is_required_and_sidecar_errors_are_not_hidden() {
        let mut rel = gh_release();
        rel.assets[0].digest = None;
        assert!(release_checksum(&rel, &rel.assets[0], |_| unreachable!()).is_err());
        rel.assets.push(GhAsset {
            name: SUM_NAME.into(),
            browser_download_url: release_url("v1.2.10", SUM_NAME),
            size: 0,
            digest: None,
        });
        let sum = release_checksum(&rel, &rel.assets[0], |_| {
            Ok(format!("{}  {EXE_NAME}\r\n", HASH.to_ascii_uppercase()).into_bytes())
        })
        .unwrap();
        assert_eq!(sum, HASH);
        assert!(parse_sidecar(format!("{HASH}  other.exe").as_bytes()).is_err());
        assert!(parse_sidecar(b"not a checksum").is_err());
        assert_eq!(
            release_checksum(&rel, &rel.assets[0], |_| Err("timeout".into())).unwrap_err(),
            "timeout"
        );
        rel.assets[0].digest = Some(format!("sha256:{HASH}"));
        assert_eq!(
            release_checksum(&rel, &rel.assets[0], |_| Ok(HASH.as_bytes().to_vec())).unwrap(),
            HASH
        );
        assert!(release_checksum(&rel, &rel.assets[0], |_| Ok(vec![b'0'; 64])).is_err());
        assert_eq!(
            release_checksum(&rel, &rel.assets[0], |_| Err("timeout".into())).unwrap(),
            HASH
        );
        rel.assets[0].digest = Some("sha256:broken".into());
        assert!(release_checksum(&rel, &rel.assets[0], |_| unreachable!()).is_err());
    }

    #[test]
    fn checks_and_installs_reserve_state_once() {
        let updater = Updater::new();
        let gate = Arc::new(std::sync::Barrier::new(8));
        let calls: Vec<_> = (0..8)
            .map(|_| {
                let updater = Arc::clone(&updater);
                let gate = Arc::clone(&gate);
                std::thread::spawn(move || {
                    gate.wait();
                    updater.begin_check().is_some()
                })
            })
            .collect();
        assert_eq!(
            calls
                .into_iter()
                .map(|call| call.join().unwrap())
                .filter(|&won| won)
                .count(),
            1
        );
        let rel = select_release(gh_release(), "1.2.9", |_| unreachable!())
            .unwrap()
            .unwrap();
        assert!(!updater.begin_install(&rel));
        let ctx = egui::Context::default();
        updater.set(State::Available(rel.clone()), &ctx);
        let mut stale = rel.clone();
        stale.url.push_str("?stale");
        assert!(!updater.begin_install(&stale));
        assert!(updater.begin_install(&rel));
        assert!(updater.begin_check().is_none());
        assert!(!updater.begin_install(&rel));
        updater.set(State::Ready(rel.version.clone()), &ctx);
        assert!(updater.begin_check().is_none());
        assert!(!updater.begin_install(&rel));
        updater.set(State::Error("temporary error".into()), &ctx);
        assert!(updater.begin_check().is_some());
        {
            let mut inner = updater.inner.lock().unwrap();
            inner.state = State::Error("rollback failed".into());
            inner.recovery_required = true;
        }
        assert!(updater.begin_check().is_none());
    }

    #[test]
    fn limits_bodies_and_redirect_hosts() {
        assert_eq!(read_limited(&b"1234"[..], 4).unwrap(), b"1234".to_vec());
        assert!(read_limited(&b"12345"[..], 4).is_err());
        assert!(is_asset_redirect(
            "https://release-assets.githubusercontent.com/file?sig=123"
        ));
        assert!(is_asset_redirect(
            "https://objects.githubusercontent.com/file"
        ));
        for url in [
            "http://objects.githubusercontent.com/file",
            "https://objects.githubusercontent.com.evil.example/file",
            "https://objects.githubusercontent.com@evil.example/file",
            "https://objects.githubusercontent.com:443/file",
            "//objects.githubusercontent.com/file",
        ] {
            assert!(!is_asset_redirect(url), "{url}");
        }
    }

    #[test]
    fn verifies_signature_sha_and_exact_length_before_accepting_download() {
        let mut data = vec![0; MIN_EXE_BYTES as usize + 8];
        data[..2].copy_from_slice(b"MZ");
        data[60..64].copy_from_slice(&64u32.to_le_bytes());
        data[64..68].copy_from_slice(b"PE\0\0");
        let (machine, magic): (u16, u16) = match std::env::consts::ARCH {
            "x86" => (0x14c, 0x10b),
            "aarch64" => (0xaa64, 0x20b),
            _ => (0x8664, 0x20b),
        };
        for (offset, value) in [(68, machine), (70, 1), (84, 240), (86, 2), (88, magic)] {
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        for (offset, value) in [
            (104, 4096u32),
            (120, 4096),
            (124, 512),
            (156, 2),
            (144, 8192),
            (148, 512),
            (340, 4096),
            (344, 512),
            (348, 512),
            (364, 0x6000_0020),
        ] {
            data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let size = data.len() as u64;
        let sha = format!("{:x}", Sha256::digest(&data));
        let mut written = Vec::new();
        let mut progress = Vec::new();
        copy_verified(&data[..], &mut written, size, &sha, |p| progress.push(p)).unwrap();
        assert_eq!(progress.last().unwrap().downloaded, size);
        assert!(progress
            .iter()
            .all(|p| p.total == size && p.downloaded <= size));
        assert!(progress
            .windows(2)
            .all(|p| p[0].downloaded < p[1].downloaded));
        assert_eq!(written.as_slice(), data.as_slice());
        for offset in [120, 124, 156] {
            let mut invalid = data.clone();
            invalid[offset..offset + 4].fill(0);
            let sha = format!("{:x}", Sha256::digest(&invalid));
            assert!(copy_verified(&invalid[..], io::sink(), size, &sha, |_| {}).is_err());
        }
        assert!(copy_verified(&data[..], io::sink(), size + 1, &sha, |_| {}).is_err());
        let mut written = Vec::new();
        assert!(copy_verified(&data[..], &mut written, size - 1, &sha, |_| {}).is_err());
        assert!(written.len() < data.len());
        assert!(copy_verified(&data[..], io::sink(), size, HASH, |_| {}).is_err());
        assert!(copy_verified(&data[..], io::sink(), size, "", |_| {}).is_err());
        data[0] = b'X';
        let wrong_signature_sha = format!("{:x}", Sha256::digest(&data));
        assert!(copy_verified(&data[..], io::sink(), size, &wrong_signature_sha, |_| {}).is_err());
    }

    #[test]
    fn rejects_dos_stub_even_with_matching_hash() {
        let mut data = vec![0; MIN_EXE_BYTES as usize];
        data[..2].copy_from_slice(b"MZ");
        let hash = format!("{:x}", Sha256::digest(&data));
        assert!(copy_verified(&data[..], io::sink(), data.len() as u64, &hash, |_| {}).is_err());
    }

    #[test]
    fn replacement_reports_restored_and_failed_rollback_separately() {
        let exe = Path::new("app.exe");
        let staged = Path::new("app.exe.new");
        let backup = Path::new("app.exe.old");
        for (fail_at, fail_rollback, expected_calls) in
            [(0, false, 1), (1, false, 3), (1, true, 3), (3, false, 2)]
        {
            let moves = [(exe, backup), (staged, exe), (backup, exe)];
            let mut calls = 0;
            let result = replace_exe(exe, staged, backup, |from, to| {
                assert_eq!((from, to), moves[calls]);
                let index = calls;
                calls += 1;
                if index == fail_at || (index == 2 && fail_rollback) {
                    return Err(io::Error::other(
                        ["backup failed", "install failed", "rollback failed"][index],
                    ));
                }
                Ok(())
            });
            assert_eq!(calls, expected_calls);
            if fail_at == 3 {
                assert!(result.is_ok());
                continue;
            }
            let err = result.unwrap_err();
            assert_eq!(err.recovery_required, fail_rollback);
            if fail_rollback {
                for part in [
                    "install failed",
                    "rollback failed",
                    "app.exe.old",
                    "app.exe.new",
                ] {
                    assert!(err.message.contains(part));
                }
            } else if fail_at == 1 {
                assert!(err.message.contains("прежняя версия восстановлена"));
            }
        }
    }
}
