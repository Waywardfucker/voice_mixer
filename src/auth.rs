use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const GITHUB_CLIENT_ID: &str = "Ov23liEOZm9CPufZbwWQ";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const SESSION_URL: &str = "https://waywardfucker.waywardfckr.workers.dev/api/auth/session";
const SERVICE_NAME: &str = "Voice Mixer";
const ENTRY_NAME: &str = "github-session";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    SignedOut,
    Checking,
    RequestingCode,
    AwaitingAuthorization {
        user_code: String,
        verification_uri: String,
    },
    Verifying,
    SignedIn {
        id: String,
        login: String,
    },
    Error(String),
}

#[derive(Default)]
struct Inner {
    state: Option<State>,
    token: Option<String>,
    last_verified: Option<Instant>,
    validation_pending: bool,
}

#[derive(Clone, Default)]
pub struct AuthManager {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Deserialize)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
}

#[derive(Deserialize)]
struct TokenPoll {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    interval: Option<u64>,
}

#[derive(Clone, Deserialize)]
struct SessionUser {
    id: String,
    login: String,
}

#[derive(Deserialize)]
struct SessionResponse {
    #[serde(rename = "sessionToken")]
    session_token: Option<String>,
    user: SessionUser,
}

#[derive(Deserialize)]
struct CachedSessionClaims {
    sub: String,
    login: String,
    exp: u64,
}

/// Reads only the display identity and expiry from a previously issued JWT.
/// The server still validates its signature for every account-bound request.
fn cached_session_user(token: &str) -> Option<SessionUser> {
    if token.len() > 4096 {
        return None;
    }
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _signature = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: CachedSessionClaims = serde_json::from_slice(&payload).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if claims.sub.is_empty() || claims.login.is_empty() || claims.exp <= now {
        return None;
    }
    Some(SessionUser {
        id: claims.sub,
        login: claims.login,
    })
}

fn retry_with_backoff<T, E>(
    mut request: impl FnMut() -> Result<T, E>,
    mut retryable: impl FnMut(&E) -> bool,
    mut pause: impl FnMut(Duration),
) -> Result<T, E> {
    for attempt in 0..3 {
        match request() {
            Err(error) if attempt < 2 && retryable(&error) => {
                pause(Duration::from_millis(500 * (1 << attempt)));
            }
            result => return result,
        }
    }
    unreachable!("the retry loop always returns its final result")
}

fn retry_network<T>(request: impl FnMut() -> Result<T, ureq::Error>) -> Result<T, ureq::Error> {
    retry_with_backoff(
        request,
        |error| {
            matches!(error, ureq::Error::Transport(_))
                || matches!(error, ureq::Error::Status(status, _) if *status >= 500)
        },
        thread::sleep,
    )
}

fn session_http_error(status: u16, body: &str) -> String {
    let code = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
    match code.as_deref() {
        Some("github_authorization_failed") => {
            "GitHub не подтвердил вход. Повторите авторизацию.".into()
        }
        Some("account_blocked") => "Доступ для этого GitHub-аккаунта отключён.".into(),
        Some("auth_not_configured" | "storage_not_configured") => {
            "Сервер входа временно не настроен. Попробуйте позже.".into()
        }
        Some("invalid_access_token") => {
            "GitHub вернул некорректный токен входа. Повторите авторизацию.".into()
        }
        _ => format!("Сервер входа ответил с ошибкой HTTP {status}. Попробуйте позже."),
    }
}

impl AuthManager {
    pub fn has_saved_session() -> bool {
        read_saved_token().is_some()
    }

    pub fn empty_for_tests() -> Self {
        let manager = Self::default();
        manager.set_state(State::SignedOut);
        manager
    }

    pub fn new() -> Self {
        let manager = Self::default();
        match read_saved_token() {
            Some(token) => {
                {
                    let mut inner = manager.inner.lock().unwrap();
                    inner.token = Some(token.clone());
                    if let Some(user) = cached_session_user(&token) {
                        inner.last_verified = Some(Instant::now() - Duration::from_secs(270));
                        inner.state = Some(State::SignedIn {
                            id: user.id,
                            login: user.login,
                        });
                    } else {
                        inner.state = Some(State::Checking);
                    }
                }
                let worker = manager.clone();
                thread::Builder::new()
                    .name("account-session-check".into())
                    .spawn(move || worker.verify_saved_session(token))
                    .ok();
            }
            None => manager.set_state(State::SignedOut),
        }
        manager
    }

    pub fn state(&self) -> State {
        self.inner
            .lock()
            .unwrap()
            .state
            .clone()
            .unwrap_or(State::SignedOut)
    }

    pub fn token(&self) -> Option<String> {
        self.inner.lock().unwrap().token.clone()
    }

    pub fn refresh_if_due(&self) {
        let token = {
            let mut inner = self.inner.lock().unwrap();
            if inner.validation_pending
                || !matches!(inner.state, Some(State::SignedIn { .. }))
                || inner
                    .last_verified
                    .is_some_and(|last| last.elapsed() < Duration::from_secs(300))
            {
                return;
            }
            inner.validation_pending = true;
            inner.token.clone()
        };
        let Some(token) = token else { return };
        let worker = self.clone();
        if thread::Builder::new()
            .name("account-session-refresh".into())
            .spawn(move || worker.refresh_session(token))
            .is_err()
        {
            self.inner.lock().unwrap().validation_pending = false;
        }
    }

    pub fn begin_login(&self) {
        if matches!(
            self.state(),
            State::RequestingCode | State::AwaitingAuthorization { .. } | State::Verifying
        ) {
            return;
        }
        self.set_state(State::RequestingCode);
        let worker = self.clone();
        if thread::Builder::new()
            .name("github-login".into())
            .spawn(move || worker.login_flow())
            .is_err()
        {
            self.set_state(State::Error("Не удалось запустить вход".into()));
        }
    }

    pub fn logout(&self) {
        remove_saved_token();
        let mut inner = self.inner.lock().unwrap();
        inner.token = None;
        inner.state = Some(State::SignedOut);
    }

    fn set_state(&self, state: State) {
        self.inner.lock().unwrap().state = Some(state);
    }

    fn verify_saved_session(&self, token: String) {
        match verify_session(&token) {
            Ok((refreshed_token, user)) => {
                let mut inner = self.inner.lock().unwrap();
                if let Some(refreshed_token) = refreshed_token {
                    let _ = store_token(&refreshed_token);
                    inner.token = Some(refreshed_token);
                }
                inner.last_verified = Some(Instant::now());
                inner.state = Some(State::SignedIn {
                    id: user.id,
                    login: user.login,
                });
            }
            Err(message) => {
                if message == "unauthorized" {
                    remove_saved_token();
                    let mut inner = self.inner.lock().unwrap();
                    inner.token = None;
                    inner.state = Some(State::SignedOut);
                } else {
                    if let Some(user) = cached_session_user(&token) {
                        let mut inner = self.inner.lock().unwrap();
                        inner.last_verified = Some(Instant::now() - Duration::from_secs(270));
                        inner.state = Some(State::SignedIn {
                            id: user.id,
                            login: user.login,
                        });
                    } else {
                        self.set_state(State::Error(
                            "Не удалось проверить вход. Проверьте интернет и повторите попытку."
                                .into(),
                        ));
                    }
                }
            }
        }
    }

    fn refresh_session(&self, token: String) {
        match verify_session(&token) {
            Ok((refreshed_token, user)) => {
                let mut inner = self.inner.lock().unwrap();
                if let Some(refreshed_token) = refreshed_token {
                    let _ = store_token(&refreshed_token);
                    inner.token = Some(refreshed_token);
                }
                inner.last_verified = Some(Instant::now());
                inner.validation_pending = false;
                inner.state = Some(State::SignedIn {
                    id: user.id,
                    login: user.login,
                });
            }
            Err(message) if message == "unauthorized" => {
                remove_saved_token();
                let mut inner = self.inner.lock().unwrap();
                inner.token = None;
                inner.validation_pending = false;
                inner.state = Some(State::SignedOut);
            }
            Err(_) => {
                let mut inner = self.inner.lock().unwrap();
                inner.validation_pending = false;
                inner.last_verified = Some(Instant::now() - Duration::from_secs(270));
            }
        }
    }

    fn login_flow(&self) {
        let device = match request_device_code() {
            Ok(code) => code,
            Err(error) => {
                self.set_state(State::Error(error));
                return;
            }
        };
        self.set_state(State::AwaitingAuthorization {
            user_code: device.user_code.clone(),
            verification_uri: device.verification_uri.clone(),
        });
        let deadline = Instant::now() + Duration::from_secs(device.expires_in.min(900));
        let mut interval = device.interval.max(5);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_secs(interval.min(60)));
            match poll_access_token(&device.device_code) {
                Ok(Some(access_token)) => {
                    self.set_state(State::Verifying);
                    match create_session(&access_token) {
                        Ok((token, user)) => {
                            if let Err(error) = store_token(&token) {
                                self.set_state(State::Error(error));
                                return;
                            }
                            let mut inner = self.inner.lock().unwrap();
                            inner.token = Some(token);
                            inner.last_verified = Some(Instant::now());
                            inner.validation_pending = false;
                            inner.state = Some(State::SignedIn {
                                id: user.id,
                                login: user.login,
                            });
                            return;
                        }
                        Err(message) => {
                            self.set_state(State::Error(message));
                            return;
                        }
                    }
                }
                Ok(None) => {}
                Err(PollError::SlowDown(next)) => {
                    interval = next.unwrap_or(interval + 5).max(interval)
                }
                Err(PollError::Temporary) => {}
                Err(PollError::Denied) => {
                    self.set_state(State::Error("Вход отменён в GitHub".into()));
                    return;
                }
                Err(PollError::Expired) => {
                    self.set_state(State::Error("Код истёк. Запустите вход ещё раз.".into()));
                    return;
                }
                Err(PollError::Failed(message)) => {
                    self.set_state(State::Error(message));
                    return;
                }
            }
        }
        self.set_state(State::Error(
            "Код входа истёк. Запустите вход ещё раз.".into(),
        ));
    }
}

#[derive(Debug)]
enum PollError {
    SlowDown(Option<u64>),
    Temporary,
    Denied,
    Expired,
    Failed(String),
}

fn default_interval() -> u64 {
    5
}

fn request_device_code() -> Result<DeviceCode, String> {
    let response = retry_network(|| {
        ureq::post(DEVICE_CODE_URL)
            .set("Accept", "application/json")
            .set("User-Agent", "Voice-Mixer")
            .timeout(Duration::from_secs(10))
            .send_form(&[("client_id", GITHUB_CLIENT_ID), ("scope", "read:user")])
    })
    .map_err(|_| "Не удалось запросить код GitHub. Проверьте подключение.".to_owned())?;
    let body = response
        .into_string()
        .map_err(|_| "GitHub вернул некорректный ответ".to_owned())?;
    serde_json::from_str(&body).map_err(|_| "GitHub вернул некорректный ответ".into())
}

fn poll_access_token(device_code: &str) -> Result<Option<String>, PollError> {
    let response = retry_network(|| {
        ureq::post(ACCESS_TOKEN_URL)
            .set("Accept", "application/json")
            .set("User-Agent", "Voice-Mixer")
            .timeout(Duration::from_secs(10))
            .send_form(&[
                ("client_id", GITHUB_CLIENT_ID),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
    })
    .map_err(|error| match error {
        ureq::Error::Transport(_) => PollError::Temporary,
        ureq::Error::Status(status, _) if status >= 500 => PollError::Temporary,
        _ => PollError::Failed("Не удалось проверить вход в GitHub".into()),
    })?;
    let body = response
        .into_string()
        .map_err(|_| PollError::Failed("GitHub вернул некорректный ответ".into()))?;
    let poll: TokenPoll = serde_json::from_str(&body)
        .map_err(|_| PollError::Failed("GitHub вернул некорректный ответ".into()))?;
    if let Some(token) = poll.access_token {
        return Ok(Some(token));
    }
    match poll.error.as_deref() {
        Some("authorization_pending") => Ok(None),
        Some("slow_down") => Err(PollError::SlowDown(poll.interval)),
        Some("access_denied") => Err(PollError::Denied),
        Some("expired_token") => Err(PollError::Expired),
        _ => Err(PollError::Failed("GitHub не подтвердил вход".into())),
    }
}

fn create_session(access_token: &str) -> Result<(String, SessionUser), String> {
    let payload = serde_json::json!({ "accessToken": access_token }).to_string();
    let response =
        match retry_network(|| {
            ureq::post(SESSION_URL)
                .set("content-type", "application/json")
                .set("User-Agent", "Voice-Mixer")
                .timeout(Duration::from_secs(12))
                .send_string(&payload)
        }) {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) => {
                let body = response.into_string().unwrap_or_default();
                return Err(session_http_error(status, &body));
            }
            Err(_) => return Err(
                "Не удалось подключиться к серверу входа. Проверьте интернет и повторите попытку."
                    .into(),
            ),
        };
    let body = response
        .into_string()
        .map_err(|_| "Сервер входа вернул некорректный ответ".to_owned())?;
    let session: SessionResponse = serde_json::from_str(&body)
        .map_err(|_| "Сервер входа вернул некорректный ответ".to_owned())?;
    if session
        .session_token
        .as_ref()
        .is_none_or(|token| token.len() < 32)
        || session.user.id.is_empty()
        || session.user.login.is_empty()
    {
        return Err("Не удалось подтвердить учётную запись".into());
    }
    Ok((session.session_token.expect("checked above"), session.user))
}

fn verify_session(token: &str) -> Result<(Option<String>, SessionUser), String> {
    let response = retry_network(|| {
        ureq::get(SESSION_URL)
            .set("Authorization", &format!("Bearer {token}"))
            .set("User-Agent", "Voice-Mixer")
            .timeout(Duration::from_secs(10))
            .call()
    })
    .map_err(|error| match error {
        ureq::Error::Status(401 | 403, _) => "unauthorized".to_owned(),
        _ => "network".to_owned(),
    })?;
    let body = response
        .into_string()
        .map_err(|_| "invalid_response".to_owned())?;
    serde_json::from_str::<SessionResponse>(&body)
        .map(|response| (response.session_token, response.user))
        .map_err(|_| "invalid_response".into())
}

fn token_path() -> PathBuf {
    crate::config::Config::path()
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("session-token")
}

fn read_saved_token() -> Option<String> {
    if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, ENTRY_NAME) {
        if let Ok(token) = entry.get_password() {
            return Some(token);
        }
    }
    std::fs::read_to_string(token_path())
        .ok()
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
}

fn store_token(token: &str) -> Result<(), String> {
    if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, ENTRY_NAME) {
        if entry.set_password(token).is_ok() {
            return Ok(());
        }
    }
    let path = token_path();
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent).map_err(|_| "Не удалось создать хранилище входа".to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).ok();
    }
    std::fs::write(&path, token)
        .map_err(|_| "Не удалось сохранить вход в защищённом хранилище".to_owned())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).ok();
    }
    Ok(())
}

fn remove_saved_token() {
    if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, ENTRY_NAME) {
        let _ = entry.delete_credential();
    }
    let _ = std::fs::remove_file(token_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unsigned_session_token(exp: u64) -> String {
        let payload = serde_json::json!({ "sub": "123", "login": "cached-user", "exp": exp });
        format!(
            "e30.{}.signature",
            URL_SAFE_NO_PAD.encode(payload.to_string())
        )
    }

    #[test]
    fn saved_session_can_be_read_for_offline_startup_only_until_expiry() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let cached = cached_session_user(&unsigned_session_token(now + 60)).unwrap();
        assert_eq!(cached.id, "123");
        assert_eq!(cached.login, "cached-user");
        assert!(cached_session_user(&unsigned_session_token(now - 1)).is_none());
        assert!(cached_session_user("not-a-session-token").is_none());
    }

    #[test]
    fn network_retry_retries_temporary_failures_but_returns_permanent_errors() {
        #[derive(Debug, PartialEq, Eq)]
        enum Failure {
            Temporary,
            Permanent,
        }

        let mut attempts = 0;
        let mut delays = Vec::new();
        let result = retry_with_backoff(
            || {
                attempts += 1;
                if attempts < 3 {
                    Err(Failure::Temporary)
                } else {
                    Ok("done")
                }
            },
            |error| *error == Failure::Temporary,
            |delay| delays.push(delay),
        );
        assert_eq!(result, Ok("done"));
        assert_eq!(attempts, 3);
        assert_eq!(
            delays,
            vec![Duration::from_millis(500), Duration::from_millis(1000)]
        );

        let mut permanent_attempts = 0;
        let result: Result<(), _> = retry_with_backoff(
            || {
                permanent_attempts += 1;
                Err(Failure::Permanent)
            },
            |error| *error == Failure::Temporary,
            |_| panic!("permanent failures must not be retried"),
        );
        assert_eq!(result, Err(Failure::Permanent));
        assert_eq!(permanent_attempts, 1);
    }

    #[test]
    fn session_http_errors_distinguish_authentication_and_service_failures() {
        assert_eq!(
            session_http_error(401, r#"{"error":"github_authorization_failed"}"#),
            "GitHub не подтвердил вход. Повторите авторизацию."
        );
        assert_eq!(
            session_http_error(403, r#"{"error":"account_blocked"}"#),
            "Доступ для этого GitHub-аккаунта отключён."
        );
        assert_eq!(
            session_http_error(503, r#"{"error":"auth_not_configured"}"#),
            "Сервер входа временно не настроен. Попробуйте позже."
        );
    }
}
