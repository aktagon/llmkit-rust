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
use crate::paths::extract_string_path;
use crate::providers::generated::providers::{provider_config, ProviderName};

/// The API error for a reply with an error status.
///
/// - `message` is the text at the provider's error message path, or the
///   whole body when the body is not JSON or holds no message there.
/// - `error_type` and `reason` are the values at the provider's error type
///   and error reason paths, `None` when the provider declares no path or the
///   body holds no value there.
/// - `retry_after` comes from the reply headers ([`retry_after`]).
/// - `retryable` comes from the provider's retry header when the provider
///   declares one, else from the status ([`retryable`]).
/// - `body` is the reply body as received.
pub(crate) fn from_reply(
    provider: ProviderName,
    status_code: u16,
    headers: &HeaderMap,
    body: &str,
) -> Error {
    let config = provider_config(provider);
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let at = |path: &str| -> Option<String> {
        let text = extract_string_path(parsed.as_ref()?, path);
        (!text.is_empty()).then_some(text)
    };
    let mut err = Error::api(
        config.slug,
        status_code,
        at(config.error_message_path).unwrap_or_else(|| body.to_string()),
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
        .and_then(|millis| Duration::try_from_secs_f64(millis / 1000.0).ok());
    if millis.is_some() {
        return millis;
    }
    let value = header_text(headers, "retry-after")?;
    match decimal(value) {
        Some(seconds) => Duration::try_from_secs_f64(seconds).ok(),
        None => http_date(value)?.checked_sub(now),
    }
}

/// The first value of the header `name`, without surrounding whitespace.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    Some(headers.get(name)?.to_str().ok()?.trim())
}

/// A number written with digits and at most one decimal point, such as `3`,
/// `1.5` or `0`. A sign, an exponent and any other text are not read, so a
/// negative value is `None`.
fn decimal(text: &str) -> Option<f64> {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let points = text.bytes().filter(|byte| *byte == b'.').count();
    if digits == 0 || points > 1 || digits + points != text.len() {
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








































































































































































































































































































































































































































































































