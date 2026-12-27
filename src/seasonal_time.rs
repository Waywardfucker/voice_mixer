#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalMoment {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

pub fn recap_year(moment: LocalMoment) -> Option<i32> {
    match (moment.month, moment.day) {
        (12, 30 | 31) => Some(moment.year),
        (1, 1) => Some(moment.year - 1),
        _ => None,
    }
}

#[allow(dead_code)] // используется как сезонный помощник и в тестах календаря
pub fn is_winter_season(moment: LocalMoment) -> bool {
    matches!(moment.month, 12 | 1 | 2)
}

/// Праздничное оформление включается автоматически на 31 декабря и 1 января
/// по местному времени. Сохранённый пользователем выбор темы при этом не меняется.
pub fn is_new_year_period(moment: LocalMoment) -> bool {
    matches!((moment.month, moment.day), (12, 31) | (1, 1))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockSource {
    Online,
    Local,
}

pub struct SeasonClock {
    online_anchor: Arc<RwLock<Option<(DateTime<Utc>, Instant)>>>,
}

impl SeasonClock {
    #[cfg(test)]
    pub(crate) fn local_only() -> Self {
        Self {
            online_anchor: Arc::new(RwLock::new(None)),
        }
    }

    pub fn new() -> Self {
        let online_anchor = Arc::new(RwLock::new(None));
        let worker_anchor = Arc::clone(&online_anchor);
        std::thread::Builder::new()
            .name("season-clock".into())
            .spawn(move || loop {
                let fetched = fetch_online_utc();
                let delay = if let Some(utc) = fetched {
                    *worker_anchor.write().unwrap_or_else(|e| e.into_inner()) =
                        Some((utc, Instant::now()));
                    Duration::from_secs(6 * 60 * 60)
                } else {
                    Duration::from_secs(5 * 60)
                };
                std::thread::sleep(delay);
            })
            .expect("не удалось запустить проверку времени");
        Self { online_anchor }
    }

    pub fn current_moment(&self) -> LocalMoment {
        let online = self
            .online_anchor
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(anchor, instant)| {
                *anchor + chrono::Duration::from_std(instant.elapsed()).unwrap_or_default()
            });
        resolve_moment(online, Local::now()).0
    }

    pub fn source(&self) -> ClockSource {
        if self
            .online_anchor
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            ClockSource::Online
        } else {
            ClockSource::Local
        }
    }
}

fn fetch_online_utc() -> Option<DateTime<Utc>> {
    let response = crate::net::request_with_retry(|| {
        crate::net::agent()
            .get("https://api.github.com")
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .timeout(Duration::from_secs(10))
            .call()
    })
    .ok()?;
    parse_http_date(response.header("Date")?)
}

fn parse_http_date(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|date| date.with_timezone(&Utc))
}

fn local_moment<Tz: TimeZone>(date: DateTime<Tz>) -> LocalMoment {
    LocalMoment {
        year: date.year(),
        month: date.month(),
        day: date.day(),
        hour: date.hour(),
        minute: date.minute(),
    }
}

fn resolve_moment(
    online_utc: Option<DateTime<Utc>>,
    local_now: DateTime<Local>,
) -> (LocalMoment, ClockSource) {
    match online_utc {
        Some(utc) => (local_moment(utc.with_timezone(&Local)), ClockSource::Online),
        None => (local_moment(local_now), ClockSource::Local),
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn parses_rfc_2822_http_date() {
        let parsed = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap();
        assert_eq!(parsed.to_rfc3339(), "1994-11-06T08:49:37+00:00");
    }

    #[test]
    fn missing_or_malformed_http_date_is_rejected() {
        assert!(parse_http_date("").is_none());
        assert!(parse_http_date("yesterday").is_none());
    }

    #[test]
    fn offline_clock_uses_windows_local_time() {
        let local = chrono::Local::now();
        let (moment, source) = resolve_moment(None, local);
        assert_eq!(source, ClockSource::Local);
        assert_eq!(moment, local_moment(local));
    }

    #[test]
    fn online_utc_is_converted_to_local_time_zone() {
        let utc = chrono::DateTime::parse_from_rfc3339("2026-12-30T23:30:00+00:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let expected = utc.with_timezone(&chrono::Local);
        let (moment, source) = resolve_moment(Some(utc), chrono::Local::now());
        assert_eq!(source, ClockSource::Online);
        assert_eq!(moment, local_moment(expected));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment(year: i32, month: u32, day: u32) -> LocalMoment {
        LocalMoment {
            year,
            month,
            day,
            hour: 12,
            minute: 0,
        }
    }

    #[test]
    fn recap_window_opens_on_december_30() {
        assert_eq!(recap_year(moment(2026, 12, 30)), Some(2026));
        assert_eq!(recap_year(moment(2026, 12, 29)), None);
    }

    #[test]
    fn recap_window_closes_on_january_2() {
        assert_eq!(recap_year(moment(2027, 1, 1)), Some(2026));
        assert_eq!(recap_year(moment(2027, 1, 2)), None);
    }

    #[test]
    fn january_first_shows_previous_year() {
        assert_eq!(recap_year(moment(2027, 1, 1)), Some(2026));
    }

    #[test]
    fn winter_season_includes_leap_day() {
        assert!(is_winter_season(moment(2028, 2, 29)));
        assert!(!is_winter_season(moment(2028, 3, 1)));
    }
}
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike, Utc};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
