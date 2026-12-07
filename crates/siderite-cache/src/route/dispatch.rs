//! Per-request cache lookup, fill, and invalidation.

use super::codec::{decode, encode};
use super::generation::{self, representation_key as make_key};
use super::policy::{
    cache_control, is_cacheable_method, request_bypasses_cache, requests_refresh, storable_ttl,
    unsupported_request,
};
use super::{DISABLED, NO_MARKERS, Policy, RouteCache, X_CACHE, cache_key, disable};
use crate::Cache;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use siderite_core::middleware::{BoxService, Next, from_fn};
use siderite_core::{ApiError, Body, IntoResponse, Request, Response};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tower::Layer;

type Hit = Option<(HeaderMap, Vec<u8>)>;

const HIT: HeaderValue = HeaderValue::from_static("hit");
const MISS: HeaderValue = HeaderValue::from_static("miss");

impl<C: Cache> Layer<BoxService> for RouteCache<C> {
    type Service = BoxService;

    fn layer(&self, inner: BoxService) -> Self::Service {
        let cache = Arc::clone(&self.cache);
        let policy = Arc::new(self.policy());
        from_fn(move |req: Request, next: Next| {
            let cache = Arc::clone(&cache);
            let policy = Arc::clone(&policy);
            async move { Dispatch { cache, policy }.run(req, next).await }
        })
        .layer(inner)
    }
}

fn with_x_cache(mut response: Response, value: HeaderValue) -> Response {
    response.headers_mut().insert(X_CACHE, value);
    response
}

/// Rebuild a cached response. A `HEAD` keeps its stored `Content-Length`
/// (the size of the `GET` representation); a `GET` gets its body length.
fn restore(method: &Method, headers: HeaderMap, body: Vec<u8>) -> Response {
    let len = HeaderValue::from(body.len());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    *response.headers_mut() = headers;
    if method != Method::HEAD {
        response.headers_mut().insert(header::CONTENT_LENGTH, len);
    }
    with_x_cache(response, HIT)
}

fn header_bytes(headers: &HeaderMap) -> usize {
    headers.iter().fold(0usize, |size, (name, value)| {
        size.saturating_add(name.as_str().len())
            .saturating_add(value.as_bytes().len())
    })
}

async fn lookup<C: Cache>(cache: &C, key: &str, policy: &Policy) -> Hit {
    let bytes = cache.get(key).await.ok()??;
    if bytes.len() > policy.max_encoded {
        return None;
    }
    decode(&bytes, policy.max_headers, policy.max_body)
}

/// Where a fill stores: under a known marker, or after admission.
enum Slot {
    Known(String),
    Absent(generation::Started, String),
}

struct Dispatch<C> {
    cache: Arc<C>,
    policy: Arc<Policy>,
}

impl<C: Cache> Dispatch<C> {
    async fn run(self, req: Request, next: Next) -> Response {
        let Self { cache, policy } = self;
        let flags = policy.flags.load(Ordering::Acquire);
        if flags & DISABLED != 0 {
            return with_x_cache(next.run(req).await, MISS);
        }
        let context = match policy.proxies.resolve(&req) {
            Ok(context) => context,
            Err(_) => {
                let error = ApiError::bad_request("Invalid proxy context.");
                return error.into_response();
            }
        };
        let target = generation::target(&req, &policy, context.scheme);
        if target.len() > policy.max_key {
            return with_x_cache(next.run(req).await, MISS);
        }
        if !is_cacheable_method(req.method()) {
            let write = generation::unsafe_method(req.method());
            let invalidate = write && flags & NO_MARKERS == 0;
            let response = next.run(req).await;
            let status = response.status();
            let succeeded = status.is_success() || status.is_redirection();
            if invalidate
                && succeeded
                && generation::invalidate(cache.as_ref(), &target, &policy)
                    .await
                    .is_err()
            {
                // A completed write cannot be undone by a cache failure.
                // Disable this layer rather than reuse stale local data.
                disable(&policy.flags);
            }
            return response;
        }
        let directives = cache_control(req.headers());
        let no_store = directives.iter().any(|(name, _)| name == "no-store");
        let refresh = requests_refresh(&directives, req.headers());
        if no_store
            || unsupported_request(req.headers())
            || request_bypasses_cache(req.headers(), &policy.bypass)
        {
            return with_x_cache(next.run(req).await, MISS);
        }
        if flags & NO_MARKERS != 0 || policy.max_new_targets == 0 {
            // No expiring markers: unsupported backend, zero lifetime or
            // a zero admission budget.
            return with_x_cache(next.run(req).await, MISS);
        }
        let backend = cache.as_ref();
        let known = match generation::peek(backend, &target).await {
            Ok(known) => known,
            Err(_) => return with_x_cache(next.run(req).await, MISS),
        };
        let scheme = context.scheme;
        let (slot, hit) = match known {
            Some(generation) => {
                let key = make_key(&req, &policy, scheme, generation);
                if key.len() > policy.max_key {
                    return with_x_cache(next.run(req).await, MISS);
                }
                let hit = if refresh {
                    None
                } else {
                    lookup(backend, &key, &policy).await
                };
                (Slot::Known(key), hit)
            }
            // No marker: nothing is reachable, and nothing is created
            // until a response is actually stored.
            None if policy.local.spent() => {
                // This window's budget is known spent: skip the epoch and
                // admission calls, the request would only be refused.
                return with_x_cache(next.run(req).await, MISS);
            }
            None => match generation::begin(backend, &policy, &target).await {
                Ok(started) => {
                    let suffix = cache_key(&req, scheme);
                    (Slot::Absent(started, suffix), None)
                }
                Err(_) => return with_x_cache(next.run(req).await, MISS),
            },
        };
        let method = req.method().clone();
        if let Some((headers, body)) = hit {
            return restore(&method, headers, body);
        }
        let response = next.run(req).await;
        let Some(ttl) = storable_ttl(&response, &policy) else {
            return with_x_cache(response, MISS);
        };
        if header_bytes(response.headers()) > policy.max_headers {
            return with_x_cache(response, MISS);
        }
        let key = match slot {
            Slot::Known(key) => Some(key),
            Slot::Absent(started, suffix) => {
                let admitted = generation::admit(backend, &target, &policy, &started);
                match admitted.await {
                    Ok(Some(generation)) => {
                        let key = generation::key_for(&policy, generation, &suffix);
                        (key.len() <= policy.max_key).then_some(key)
                    }
                    _ => None,
                }
            }
        };
        let Some(key) = key else {
            return with_x_cache(response, MISS);
        };
        let (mut parts, body) = response.into_parts();
        let limit = usize::try_from(policy.max_body).unwrap_or(usize::MAX);
        let bytes = match body.into_bytes_limited(limit).await {
            Ok(bytes) => bytes,
            Err(_) => {
                let error = ApiError::internal("Cache body read failed.");
                return error.into_response();
            }
        };
        if let Ok(payload) = encode(&parts.headers, &bytes)
            && payload.len() <= policy.max_encoded
        {
            let _ = cache.set(&key, payload, Some(ttl)).await;
        }
        parts.headers.insert(X_CACHE, MISS);
        Response::from_parts(parts, Body::from(bytes))
    }
}
