//! HTTP request bypass and response admission rules.

use super::{KEYED_HEADERS, Policy, codec};
use http::header::{CACHE_CONTROL, SET_COOKIE, VARY};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use siderite_core::Response;
use std::time::Duration;

pub(super) type Directive = (String, Option<String>);

pub(super) fn is_cacheable_method(method: &Method) -> bool {
    method == Method::GET || method == Method::HEAD
}

pub(super) fn request_bypasses_cache(headers: &HeaderMap, bypass: &[HeaderName]) -> bool {
    bypass.iter().any(|name| headers.contains_key(name))
        || headers.keys().any(looks_like_credential)
}

/// Header names that commonly carry credentials (`X-Auth-Token`,
/// `X-Session-Id`, `X-Jwt`, `X-Access-Key`, ...). Errs toward bypassing: a
/// false positive only skips the cache, a false negative serves a private
/// response to anyone.
fn looks_like_credential(name: &HeaderName) -> bool {
    const NEEDLES: [&str; 8] = [
        "auth",
        "token",
        "session",
        "jwt",
        "secret",
        "api-key",
        "apikey",
        "access-key",
    ];
    let name = name.as_str();
    NEEDLES.iter().any(|needle| name.contains(needle))
}

/// True when `Vary` names `*` or a header that is not part of the key.
fn varies_outside_key(headers: &HeaderMap) -> bool {
    headers
        .get_all(VARY)
        .iter()
        .flat_map(|value| value.to_str().unwrap_or("*").split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .any(|name| {
            !KEYED_HEADERS
                .iter()
                .any(|keyed| keyed.as_str().eq_ignore_ascii_case(name))
        })
}

/// `Cache-Control` directives as lowercase `(name, value)` pairs.
pub(super) fn cache_control(headers: &HeaderMap) -> Vec<(String, Option<String>)> {
    headers
        .get_all(CACHE_CONTROL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|text| text.split(','))
        .filter_map(|directive| {
            let (name, value) = match directive.split_once('=') {
                Some((name, value)) => {
                    let value = value.trim().trim_matches('"').to_owned();
                    (name, Some(value))
                }
                None => (directive, None),
            };
            let name = name.trim().trim_matches('"').to_ascii_lowercase();
            (!name.is_empty()).then_some((name, value))
        })
        .collect()
}

/// True when any `Cache-Control` directive is `no-store`, `no-cache` or
/// `private`. This layer never revalidates, so `no-cache` means "do not
/// store" here.
pub(super) fn cache_control_forbids_store(headers: &HeaderMap) -> bool {
    cache_control(headers)
        .iter()
        .any(|(name, _)| forbids_store(name))
}

fn forbids_store(name: &str) -> bool {
    matches!(name, "no-store" | "no-cache" | "private")
}

/// How long to store `response`, or `None` when it must not be stored.
pub(super) fn storable_ttl(response: &Response, policy: &Policy) -> Option<Duration> {
    let headers = response.headers();
    let eligible = response.status() == StatusCode::OK
        && !headers.contains_key(SET_COOKIE)
        && !cache_control_forbids_store(headers)
        && !varies_outside_key(headers)
        && !headers.contains_key(header::TRAILER)
        && response
            .body()
            .exact_len()
            .is_some_and(|len| len <= policy.max_body);
    if !eligible {
        return None;
    }
    let directives = cache_control(headers);
    let public = directives.iter().any(|(name, _)| name == "public");
    if !public && policy.default_ttl.is_none() {
        return None;
    }
    let seconds = |wanted: &str| {
        directives
            .iter()
            .find(|(name, _)| name == wanted)
            .and_then(|(_, value)| value.as_deref()?.parse::<u64>().ok())
    };
    let ttl = seconds("s-maxage")
        .or_else(|| seconds("max-age"))
        .map(Duration::from_secs)
        .or(policy.default_ttl)?;
    let remaining = ttl.checked_sub(codec::initial_age(headers)?)?;
    let remaining = remaining.min(policy.generation_ttl);
    (remaining > Duration::ZERO).then_some(remaining)
}

pub(super) fn unsupported_request(headers: &HeaderMap) -> bool {
    [
        header::RANGE,
        header::IF_RANGE,
        header::IF_MATCH,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::IF_UNMODIFIED_SINCE,
    ]
    .iter()
    .any(|header| headers.contains_key(header))
}

pub(super) fn requests_refresh(items: &[Directive], h: &HeaderMap) -> bool {
    let forced = items.iter().any(|(name, _)| needs_refresh(name));
    let pragma = h.get(header::PRAGMA).is_some_and(pragma_no_cache);
    forced || pragma
}

fn needs_refresh(name: &str) -> bool {
    matches!(name, "no-cache" | "max-age" | "min-fresh")
}

fn pragma_no_cache(value: &HeaderValue) -> bool {
    value.as_bytes().eq_ignore_ascii_case(b"no-cache")
}
