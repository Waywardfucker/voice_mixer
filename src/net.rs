use eframe::egui::{
    self,
    load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError},
};
use std::collections::HashMap;
use std::io::Read as _;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

/// Prefers IPv4 without discarding IPv6. On machines with a broken IPv6 route,
/// trying the unreachable family first makes every request wait for a timeout.
fn order_addresses(addresses: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut ordered: Vec<SocketAddr> = addresses.into_iter().collect();
    ordered.sort_by_key(|address| u8::from(address.is_ipv6()));
    ordered.dedup();
    ordered
}

fn prefer_ipv4(netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
    Ok(order_addresses(netloc.to_socket_addrs()?))
}

pub fn builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new()
        .resolver(prefer_ipv4)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(READ_TIMEOUT)
        .timeout_write(WRITE_TIMEOUT)
}

pub fn agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| builder().build()).clone()
}

fn retry_delay(error: &ureq::Error, attempt: u32) -> Duration {
    if let ureq::Error::Status(status, response) = error {
        if matches!(*status, 429 | 502 | 503 | 504) {
            if let Some(seconds) = response
                .header("Retry-After")
                .and_then(|value| value.trim().parse::<u64>().ok())
            {
                return Duration::from_secs(seconds.min(5));
            }
        }
    }
    Duration::from_millis(350 * (1 << attempt))
}

fn retryable(error: &ureq::Error) -> bool {
    matches!(error, ureq::Error::Transport(_))
        || matches!(error, ureq::Error::Status(status, _) if *status == 429 || *status >= 500)
}

pub fn request_with_retry(
    mut request: impl FnMut() -> Result<ureq::Response, ureq::Error>,
) -> Result<ureq::Response, ureq::Error> {
    for attempt in 0..3 {
        match request() {
            Err(error) if attempt < 2 && retryable(&error) => {
                thread::sleep(retry_delay(&error, attempt));
            }
            result => return result,
        }
    }
    unreachable!("the retry loop always returns its final result")
}

#[cfg(test)]
pub fn retry_with_backoff<T, E>(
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

#[derive(Clone)]
struct LoadedFile {
    bytes: Arc<[u8]>,
    mime: Option<String>,
}

type CacheEntry = Result<LoadedFile, String>;

/// Network loader for markdown images. It uses the same IPv4-first, retrying
/// client as the rest of Voice Mixer instead of egui_extras' default client.
#[derive(Default)]
pub struct HttpBytesLoader {
    cache: Arc<Mutex<HashMap<String, Option<CacheEntry>>>>,
}

impl HttpBytesLoader {
    pub const ID: &'static str = egui::generate_loader_id!(HttpBytesLoader);
}

fn load_http_file(uri: &str) -> Result<LoadedFile, String> {
    let response = request_with_retry(|| {
        agent()
            .get(uri)
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .set("Accept", "image/*,*/*;q=0.5")
            .timeout(Duration::from_secs(15))
            .call()
    })
    .map_err(|error| format!("Не удалось загрузить изображение: {error}"))?;
    if response.status() != 200 {
        return Err(format!("Сервер вернул HTTP {}", response.status()));
    }
    let mime = response.header("Content-Type").map(str::to_owned);
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Не удалось прочитать изображение: {error}"))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("Изображение слишком большое".into());
    }
    Ok(LoadedFile {
        bytes: bytes.into(),
        mime,
    })
}

impl BytesLoader for HttpBytesLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !(uri.starts_with("https://") || uri.starts_with("http://")) {
            return Err(LoadError::NotSupported);
        }
        let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(entry) = cache.get(uri).cloned() {
            return match entry {
                Some(Ok(file)) => Ok(BytesPoll::Ready {
                    size: None,
                    bytes: Bytes::Shared(file.bytes),
                    mime: file.mime,
                }),
                Some(Err(error)) => Err(LoadError::Loading(error)),
                None => Ok(BytesPoll::Pending { size: None }),
            };
        }
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(uri.to_owned(), None);
        drop(cache);

        let uri_owned = uri.to_owned();
        let cache = self.cache.clone();
        let ctx = ctx.clone();
        let spawned = thread::Builder::new()
            .name("markdown-image".into())
            .spawn(move || {
                let result = load_http_file(&uri_owned);
                cache
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(uri_owned, Some(result));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.cache
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(
                    uri.to_owned(),
                    Some(Err("Не удалось запустить загрузку".into())),
                );
            return Err(LoadError::Loading("Не удалось запустить загрузку".into()));
        }
        Ok(BytesPoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(uri);
    }

    fn forget_all(&self) {
        self.cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .filter_map(|entry| entry.as_ref()?.as_ref().ok())
            .map(|file| file.bytes.len() + file.mime.as_ref().map_or(0, String::len))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_puts_ipv4_first_but_keeps_ipv6_as_fallback() {
        let v6_a: SocketAddr = "[2606:4700::1]:443".parse().unwrap();
        let v6_b: SocketAddr = "[2606:4700::2]:443".parse().unwrap();
        let v4: SocketAddr = "104.21.16.1:443".parse().unwrap();
        let ordered = order_addresses([v6_a, v4, v6_b]);
        assert_eq!(ordered[0], v4);
        assert!(ordered[1..].iter().all(SocketAddr::is_ipv6));
        assert_eq!(ordered.len(), 3);
    }
}
