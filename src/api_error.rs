//! Builds [`Error::Api`] from a provider's HTTP reply (ADR-113).
//!
//! [`from_reply`] is the one function that turns a non-2xx reply into an API
//! error. Every send path calls it, most of them through
//! [`crate::http::Reply::success`], so every such error carries the same
//! fields read the same way.

use std::time::Duration;

use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::error::{retryable_status, Error};
use crate::paths::navigate_path;
use crate::providers::generated::providers::{provider_config, ProviderName};

/// The API error for a reply with an error status.
///
/// - `message` is the text at the provider's error message path. A body
///   that is not JSON, an empty body, and a path that is absent or holds an
///   object, an array, null or empty text give `HTTP <status>`, for example
///   `HTTP 502`. The body is never the message, because `Display` prints the
///   message (ADR-113 ERR-007).
/// - `error_type` and `reason` are the texts at the provider's error type
///   and error reason paths, `None` when the provider declares no path or the
///   body holds no text there.
/// - `retry_after` comes from the reply headers ([`retry_after`]).
/// - `retryable` comes from the provider's retry header when the provider
///   declares one, else from the status ([`retryable`]).
/// - `body` is the reply body as received.
/// - `step` is the request the reply answers, for a request of a job or file
///   call (ADR-113 Amendment 1); `None` for every other call.
pub(crate) fn from_reply(
    provider: ProviderName,
    status_code: u16,
    headers: &HeaderMap,
    body: &str,
    step: Option<crate::CallStep>,
) -> Error {
    let config = provider_config(provider);
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    // The text at a path: a string as it is, a number or a boolean in its
    // printed form. An object and an array are not text, as in the Go and
    // TypeScript SDKs.
    let at = |path: &str| -> Option<String> {
        if path.is_empty() {
            return None;
        }
        let text = match navigate_path(parsed.as_ref()?, path)? {
            Value::String(text) => text.clone(),
            value @ (Value::Number(_) | Value::Bool(_)) => value.to_string(),
            Value::Null | Value::Array(_) | Value::Object(_) => return None,
        };
        (!text.is_empty()).then_some(text)
    };
    let mut err = Error::api(
        config.slug,
        status_code,
        at(config.error_message_path).unwrap_or_else(|| format!("HTTP {status_code}")),
    )
    .retryable(retryable(config.retryable_header, status_code, headers))
    .body(body);
    if let Some(error_type) = at(config.error_type_path) {
        err = err.error_type(error_type);
    }
    if let Some(reason) = at(config.error_reason_path) {
        err = err.reason(reason);
    }
    if let Some(wait) = retry_after(headers, crate::clock::unix_time()) {
        err = err.retry_after(wait);
    }
    if let Some(step) = step {
        err = err.step(step);
    }
    err
}

/// Whether the same request may succeed when sent again.
///
/// `header` is the name of the reply header in which the provider says so,
/// empty when the provider documents none. A reply that carries it with the
/// value `true` or `false` is answered by that value. Every other reply
/// follows the status rule: 429, or 500 and above.
fn retryable(header: &str, status_code: u16, headers: &HeaderMap) -> bool {
    if !header.is_empty() {
        match header_text(headers, header) {
            Some("true") => return true,
            Some("false") => return false,
            _ => {}
        }
    }
    retryable_status(status_code)
}

/// How long the provider asks the caller to wait before a retry.
///
/// Reads `retry-after-ms` (milliseconds) first, then `retry-after`: seconds,
/// which may have a fraction, or an HTTP date, measured from `now` (time
/// since the Unix epoch). `None` when the reply names no wait, or names one
/// that cannot be read or lies in the past. `Some(Duration::ZERO)` when the
/// provider says to retry now.
pub(crate) fn retry_after(headers: &HeaderMap, now: Duration) -> Option<Duration> {
    let millis = header_text(headers, "retry-after-ms")
        .and_then(decimal)
        .and_then(whole_millis);
    if millis.is_some() {
        return millis;
    }
    let value = header_text(headers, "retry-after")?;
    match decimal(value) {
        Some(seconds) => whole_millis(seconds * 1000.0),
        None => {
            let wait = http_date(value)?.checked_sub(now)?;
            whole_millis(wait.as_secs_f64() * 1000.0)
        }
    }
}

/// A count of milliseconds as a wait, rounded half up to a whole millisecond,
/// as the Go and TypeScript SDKs round it (ADR-113 ERR-003). `None` when the
/// count is too large for a `Duration`.
fn whole_millis(millis: f64) -> Option<Duration> {
    let rounded = (millis + 0.5).floor();
    if !(0.0..u64::MAX as f64).contains(&rounded) {
        return None;
    }
    Some(Duration::from_millis(rounded as u64))
}

/// The first value of the header `name`, without surrounding whitespace.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    Some(headers.get(name)?.to_str().ok()?.trim())
}

/// A number written as digits, then optionally a point and more digits, such
/// as `3`, `1.5` or `0`. A sign, an exponent, a number that starts or ends
/// with the point and any other text are not read, so a negative value is
/// `None`. The three full-tier SDKs read the same form (ADR-113 ERR-003).
fn decimal(text: &str) -> Option<f64> {
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    if !all_digits(whole) || fraction.is_some_and(|fraction| !all_digits(fraction)) {
        return None;
    }
    text.parse().ok()
}

/// An HTTP date in the IMF-fixdate form (RFC 9110, section 5.6.7), such as
/// `Mon, 21 Dec 2026 12:00:07 GMT`, as time since the Unix epoch. The day
/// name must be one of the seven; it is not checked against the date. `None`
/// for any other text and for a date before 1970.
fn http_date(text: &str) -> Option<Duration> {
    const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let (day_name, rest) = text.split_once(", ")?;
    if !DAY_NAMES.contains(&day_name) {
        return None;
    }
    let date = chrono::NaiveDateTime::parse_from_str(rest, "%d %b %Y %H:%M:%S GMT").ok()?;
    u64::try_from(date.and_utc().timestamp())
        .ok()
        .map(Duration::from_secs)
}

// Tests may write a JSON artifact with serde_json; clippy.toml refuses it in
// library code.

































































































































































































































































































































































































































































































































