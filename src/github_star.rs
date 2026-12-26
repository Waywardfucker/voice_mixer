use serde::Deserialize;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const CLIENT_ID: &str = "Ov23liEOZm9CPufZbwWQ";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const STAR_STATUS_URL: &str = "https://api.github.com/user/starred/Waywardfucker/voice_mixer";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StarCheckState {
    Idle,
    RequestingDeviceCode,
    AwaitingAuthorization {
        user_code: String,
        verification_uri: String,
    },
    Starred,
    NotStarred,
    Error(String),
}

#[derive(Clone)]
pub struct StarChecker {
    state: Arc<Mutex<StarCheckState>>,
    cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

#[derive(Debug, PartialEq, Eq)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_poll_interval")]
    interval: u64,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
    #[serde(default)]
    interval: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StarApiError {
    Unauthorized,
    Forbidden,
    Transport(String),
    UnexpectedStatus(u16),
}

impl fmt::Display for StarApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => write!(formatter, "GitHub не подтвердил авторизацию"),
            Self::Forbidden => write!(formatter, "GitHub ограничил проверку. Попробуйте позже"),
            Self::Transport(message) => {
                write!(formatter, "Не удалось связаться с GitHub: {message}")
            }
            Self::UnexpectedStatus(status) => {
                write!(formatter, "GitHub вернул неожиданный ответ ({status})")
            }
        }
    }
}

impl StarChecker {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(StarCheckState::Idle)),
            cancel: Arc::new(Mutex::new(None)),
        }
    }

    pub fn begin_check(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(
            *state,
            StarCheckState::RequestingDeviceCode | StarCheckState::AwaitingAuthorization { .. }
        ) {
            return Err("Проверка уже выполняется".into());
        }
        *state = StarCheckState::RequestingDeviceCode;
        drop(state);

        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel.clone());
        let state = Arc::clone(&self.state);
        thread::Builder::new()
            .name("github-star-check".into())
            .spawn(move || run_device_flow(state, cancel))
            .map_err(|error| {
                *self.state.lock().unwrap_or_else(|e| e.into_inner()) =
                    StarCheckState::Error(error.to_string());
                error.to_string()
            })?;
        Ok(())
    }

    pub fn state(&self) -> StarCheckState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn cancel(&self) {
        if let Some(cancel) = self.cancel.lock().unwrap_or_else(|e| e.into_inner()).take() {
            cancel.store(true, Ordering::Relaxed);
        }
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = StarCheckState::Idle;
    }
}

fn default_poll_interval() -> u64 {
    5
}

fn run_device_flow(state: Arc<Mutex<StarCheckState>>, cancel: Arc<AtomicBool>) {
    let device = match request_device_code() {
        Ok(device) => device,
        Err(error) => {
            set_state(&state, &cancel, StarCheckState::Error(error));
            return;
        }
    };
    if cancel.load(Ordering::Relaxed) {
        return;
    }

    set_state(
        &state,
        &cancel,
        StarCheckState::AwaitingAuthorization {
            user_code: device.user_code.clone(),
            verification_uri: device.verification_uri.clone(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(device.expires_in);
    let mut interval = device.interval.max(5);
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        if !sleep_cancellable(Duration::from_secs(interval), &cancel) {
            return;
        }
        let poll_result = request_access_token(&device.device_code);
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match poll_result {
            Ok(TokenPoll::Authorized(token)) => {
                let outcome = match check_starred(&token) {
                    Ok(true) => StarCheckState::Starred,
                    Ok(false) => StarCheckState::NotStarred,
                    Err(error) => StarCheckState::Error(error.to_string()),
                };
                set_state(&state, &cancel, outcome);
                return;
            }
            Ok(TokenPoll::Pending) => {}
            Ok(TokenPoll::SlowDown(next_interval)) => {
                interval = next_interval
                    .unwrap_or(interval.saturating_add(5))
                    .max(interval);
            }
            Ok(TokenPoll::Denied) => {
                set_state(
                    &state,
                    &cancel,
                    StarCheckState::Error("Авторизация отменена в GitHub".into()),
                );
                return;
            }
            Ok(TokenPoll::Expired) => {
                set_state(
                    &state,
                    &cancel,
                    StarCheckState::Error(
                        "Код авторизации истёк. Запустите проверку ещё раз".into(),
                    ),
                );
                return;
            }
            Ok(TokenPoll::Failed(message)) => {
                set_state(&state, &cancel, StarCheckState::Error(message));
                return;
            }
            Err(error) => {
                set_state(&state, &cancel, StarCheckState::Error(error));
                return;
            }
        }
    }
    if !cancel.load(Ordering::Relaxed) {
        set_state(
            &state,
            &cancel,
            StarCheckState::Error("Код авторизации истёк. Запустите проверку ещё раз".into()),
        );
    }
}

fn set_state(state: &Mutex<StarCheckState>, cancel: &AtomicBool, next: StarCheckState) {
    if !cancel.load(Ordering::Relaxed) {
        *state.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }
}

fn sleep_cancellable(duration: Duration, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + duration;
    while Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        thread::sleep((end - Instant::now()).min(Duration::from_millis(100)));
    }
    !cancel.load(Ordering::Relaxed)
}

fn request_device_code() -> Result<DeviceCode, String> {
    let response = crate::net::request_with_retry(|| {
        crate::net::agent()
            .post(DEVICE_CODE_URL)
            .set("Accept", "application/json")
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .timeout(Duration::from_secs(10))
            .send_form(&[("client_id", CLIENT_ID)])
    })
    .map_err(|error| format!("Не удалось запросить код GitHub: {error}"))?;
    let body = response
        .into_string()
        .map_err(|error| format!("Не удалось прочитать ответ GitHub: {error}"))?;
    parse_device_code(&body).map_err(|error| format!("GitHub не вернул код авторизации: {error}"))
}

fn parse_device_code(body: &str) -> Result<DeviceCode, serde_json::Error> {
    let response: DeviceCodeResponse = serde_json::from_str(body)?;
    Ok(DeviceCode {
        device_code: response.device_code,
        user_code: response.user_code,
        verification_uri: response.verification_uri,
        expires_in: response.expires_in,
        interval: response.interval,
    })
}

enum TokenPoll {
    Authorized(String),
    Pending,
    SlowDown(Option<u64>),
    Denied,
    Expired,
    Failed(String),
}

fn request_access_token(device_code: &str) -> Result<TokenPoll, String> {
    let response = crate::net::request_with_retry(|| {
        crate::net::agent()
            .post(ACCESS_TOKEN_URL)
            .set("Accept", "application/json")
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .timeout(Duration::from_secs(10))
            .send_form(&[
                ("client_id", CLIENT_ID),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
    })
    .map_err(|error| format!("Не удалось проверить авторизацию GitHub: {error}"))?;
    let body = response
        .into_string()
        .map_err(|error| format!("Не удалось прочитать ответ GitHub: {error}"))?;
    parse_token_poll(&body).map_err(|error| format!("Неверный ответ GitHub: {error}"))
}

fn parse_token_poll(body: &str) -> Result<TokenPoll, serde_json::Error> {
    let response: TokenResponse = serde_json::from_str(body)?;
    if let Some(token) = response.access_token {
        return Ok(TokenPoll::Authorized(token));
    }
    match response.error.as_deref() {
        Some("authorization_pending") => Ok(TokenPoll::Pending),
        Some("slow_down") => Ok(TokenPoll::SlowDown(response.interval)),
        Some("access_denied") => Ok(TokenPoll::Denied),
        Some("expired_token") => Ok(TokenPoll::Expired),
        Some(other) => Ok(TokenPoll::Failed(
            response
                .error_description
                .unwrap_or_else(|| other.to_string()),
        )),
        None => Ok(TokenPoll::Failed(
            "GitHub не вернул токен авторизации".into(),
        )),
    }
}

pub fn check_starred(token: &str) -> Result<bool, StarApiError> {
    let authorization = format!("Bearer {token}");
    match crate::net::request_with_retry(|| {
        crate::net::agent()
            .get(STAR_STATUS_URL)
            .set("Accept", "application/vnd.github+json")
            .set("X-GitHub-Api-Version", "2022-11-28")
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .set("Authorization", &authorization)
            .timeout(Duration::from_secs(10))
            .call()
    }) {
        Ok(response) => status_is_starred(response.status()),
        Err(ureq::Error::Status(status, _)) => status_is_starred(status),
        Err(ureq::Error::Transport(error)) => Err(StarApiError::Transport(error.to_string())),
    }
}

fn status_is_starred(status: u16) -> Result<bool, StarApiError> {
    match status {
        204 => Ok(true),
        404 => Ok(false),
        401 => Err(StarApiError::Unauthorized),
        403 => Err(StarApiError::Forbidden),
        other => Err(StarApiError::UnexpectedStatus(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_code_response() {
        let parsed = parse_device_code(
            r#"{"device_code":"device","user_code":"ABCD-EFGH","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(parsed.user_code, "ABCD-EFGH");
        assert_eq!(parsed.interval, 5);
        assert_eq!(parsed.expires_in, 900);
    }

    #[test]
    fn parses_pending_and_slow_down_responses() {
        assert!(matches!(
            parse_token_poll(r#"{"error":"authorization_pending"}"#).unwrap(),
            TokenPoll::Pending
        ));
        assert!(matches!(
            parse_token_poll(r#"{"error":"slow_down","interval":10}"#).unwrap(),
            TokenPoll::SlowDown(Some(10))
        ));
    }

    #[test]
    fn parses_expired_and_denied_responses() {
        assert!(matches!(
            parse_token_poll(r#"{"error":"expired_token"}"#).unwrap(),
            TokenPoll::Expired
        ));
        assert!(matches!(
            parse_token_poll(r#"{"error":"access_denied"}"#).unwrap(),
            TokenPoll::Denied
        ));
    }

    #[test]
    fn malformed_oauth_json_is_rejected() {
        assert!(parse_device_code("not json").is_err());
        assert!(parse_token_poll("not json").is_err());
    }

    #[test]
    fn maps_star_endpoint_statuses() {
        assert_eq!(status_is_starred(204), Ok(true));
        assert_eq!(status_is_starred(404), Ok(false));
        assert_eq!(status_is_starred(401), Err(StarApiError::Unauthorized));
        assert_eq!(status_is_starred(403), Err(StarApiError::Forbidden));
    }
}
