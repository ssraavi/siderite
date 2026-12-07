//! [`RouteCache`]: HTTP GET/HEAD response cache as an `App` layer.

use crate::{Cache, CacheError};
use http::header::PROXY_AUTHORIZATION;
use http::header::{ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, COOKIE, HOST};
use http::{HeaderName, HeaderValue};
use siderite_core::Request;
use siderite_core::middleware::TrustedProxies;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

mod codec;
mod dispatch;
mod generation;
mod policy;

type CacheResult<T> = Result<T, CacheError>;

const X_CACHE: HeaderName = HeaderName::from_static("x-cache");

/// Largest body stored by default (1 MiB).
pub const DEFAULT_MAX_BODY_BYTES: u64 = 1024 * 1024;

/// Default lifetime of a target's generation marker (one hour).
pub const DEFAULT_GENERATION_TTL: Duration = Duration::from_secs(3600);

/// Default admission budget: new markers per namespace per
/// `generation_ttl` window.
pub const DEFAULT_MAX_NEW_TARGETS: u64 = 10_000;

/// Shared flag: a failed invalidation disabled the layer.
const DISABLED: u8 = 1;
/// Shared flag: no expiring generation markers (unsupported backend or a
/// zero `generation_ttl`), so the layer neither stores nor invalidates.
const NO_MARKERS: u8 = 2;
/// Shared flag: a marker admission failure was already logged.
const ADMIT_WARNED: u8 = 4;

/// Request headers that are part of the cache key; a response may `Vary` on
/// these and still be stored.
const KEYED_HEADERS: [HeaderName; 2] = [ACCEPT, ACCEPT_ENCODING];

/// Middleware that caches successful GET and HEAD responses.
///
/// Caching is **opt-in**. There are two ways to opt a route in:
///
/// * **Per response.** Put the layer on the whole app; it stores only
///   responses marked `Cache-Control: public` (for example with
///   [`Cached::public`](siderite_core::Cached)). Everything else passes
///   through.
/// * **Per route.** Put the layer on one route with `MethodRouter::layer` and
///   set [`default_ttl`](RouteCache::default_ttl); that route's responses are
///   stored without a `public` marker.
///
/// ```
/// use siderite_cache::{MemoryCache, RouteCache};
/// use siderite_core::{App, Cached, get};
/// use std::time::Duration;
///
/// let cache = MemoryCache::new(1024);
/// let _app = App::new()
///     // Opted in by its response.
///     .route("/news", get(|| async {
///         Cached::public(Duration::from_secs(60), "news")
///     }))
///     // Opted in by placement.
///     .route("/stats", get(|| async { "stats" }).layer(
///         RouteCache::new(cache.clone())
///             .default_ttl(Duration::from_secs(30)),
///     ))
///     // Never stored: no `public` marker.
///     .route("/me", get(|| async { "private" }))
///     .layer(RouteCache::new(cache));
/// ```
///
/// Do not set `default_ttl` on an app-wide layer unless every GET route in
/// the app is safe to share between users.
///
/// # Behaviour
/// * Only GET and HEAD responses are stored. Successful unsafe target
///   writes rotate a shared generation across every representation.
///   Related URI dependencies require explicit application invalidation.
/// * The cache key is the method, scheme, `Host`, path and query (as
///   received), plus the request's `Accept` and `Accept-Encoding` values, so
///   virtual hosts sharing one cache never see each other's responses.
/// * Requests carrying credentials bypass the cache: `Authorization`,
///   `Proxy-Authorization`, `Cookie`, `X-API-Key`, any header whose name
///   contains `auth`, `token`, `session`, `jwt`, `secret`, `api-key`,
///   `apikey` or `access-key`, and any header added with
///   [`RouteCache::bypass_header`]. Such requests are neither
///   answered from nor stored in the cache.
/// * Responses are stored only when the status is 200, there is no
///   `Set-Cookie`, `Cache-Control` does not contain `no-store`, `no-cache` or
///   `private`, `Vary` names no header outside the key, and the body length
///   is known and at most [`RouteCache::max_body_bytes`]. Streaming bodies
///   (server-sent events, file streams) pass through untouched.
/// * On top of that, a response needs `Cache-Control: public` unless
///   [`default_ttl`](RouteCache::default_ttl) is set.
/// * The entry lives for `s-maxage`, else `max-age`, else `default_ttl`. A
///   `public` response without any of these, or with a lifetime of zero, is
///   not stored.
/// * Request no-cache refreshes; no-store bypasses without deleting older
///   entries. Unsupported conditionals and ranges bypass. Date is retained
///   and Age includes origin age and residence. Entries are versioned.
/// * Namespaces isolate layers by default. Stable namespaces intentionally
///   share generations; key, header and encoded byte admission is bounded.
/// * Every GET/HEAD response is tagged with `x-cache: hit` or `x-cache: miss`.
///
/// Cache backend failures fail open: the request is served and treated as a
/// miss. Failed write invalidation disables this layer. A database commit
/// and distributed cache invalidation are separate operations; other nodes
/// need an outage/restart consistency policy. No secret values are logged.
#[derive(Clone, Debug)]
pub struct RouteCache<C> {
    cache: Arc<C>,
    default_ttl: Option<Duration>,
    max_body: u64,
    bypass: Arc<Vec<HeaderName>>,
    keys: Arc<generation::Keys>,
    local: Arc<generation::Local>,
    proxies: TrustedProxies,
    flags: Arc<AtomicU8>,
    max_key: usize,
    max_headers: usize,
    max_encoded: usize,
    generation_ttl: Duration,
    max_new_targets: u64,
}

impl<C: Cache> RouteCache<C> {
    /// Cache GET/HEAD 200 responses marked `Cache-Control: public` in
    /// `cache`.
    #[must_use]
    pub fn new(cache: C) -> Self {
        Self {
            cache: Arc::new(cache),
            default_ttl: None,
            max_body: DEFAULT_MAX_BODY_BYTES,
            keys: Arc::new(generation::Keys::new(&uuid::Uuid::new_v4().to_string())),
            local: Arc::new(generation::Local::new()),
            proxies: TrustedProxies::default(),
            flags: Arc::new(AtomicU8::new(0)),
            max_key: 4096,
            max_headers: 8192,
            max_encoded: 2 * 1024 * 1024,
            generation_ttl: DEFAULT_GENERATION_TTL,
            max_new_targets: DEFAULT_MAX_NEW_TARGETS,
            bypass: Arc::new(vec![
                AUTHORIZATION,
                PROXY_AUTHORIZATION,
                COOKIE,
                HeaderName::from_static("x-api-key"),
            ]),
        }
    }

    /// Set a stable app/deployment namespace for intentionally shared caches.
    ///
    /// Args:
    ///     namespace: Identity distinct from incompatible apps or revisions.
    ///
    /// Returns:
    ///     Configured layer; the default namespace is unique per instance.
    #[must_use]
    pub fn namespace(mut self, namespace: impl Into<String>) -> Self {
        self.keys = Arc::new(generation::Keys::new(&namespace.into()));
        self
    }

    /// Resolve cache request scheme with the shared trusted-peer policy.
    ///
    /// Args:
    ///     proxies: Same immediate-peer policy used by other middleware.
    ///
    /// Returns:
    ///     Layer ignoring forwarded headers from untrusted peers.
    #[must_use]
    pub fn trusted_proxies(mut self, proxies: TrustedProxies) -> Self {
        self.proxies = proxies;
        self
    }

    /// Bound keys, stored header bytes and serialized response bytes.
    ///
    /// Args:
    ///     key: Maximum key bytes, including namespace and generation.
    ///     hdrs: Maximum stored header-name/value bytes.
    ///     encoded: Maximum versioned serialized response size.
    ///
    /// Returns:
    ///     Layer bypassing oversized entries without failing the origin.
    #[must_use]
    pub fn byte_limits(self, key: usize, hdrs: usize, encoded: usize) -> Self {
        let mut settings = self;
        settings.max_key = key;
        settings.max_headers = hdrs;
        settings.max_encoded = encoded;
        settings
    }

    /// Set the lifetime of per-target generation markers.
    ///
    /// Markers are created with this expiry (default
    /// [`DEFAULT_GENERATION_TTL`], one hour) and stored representations
    /// never outlive it: a representation's TTL is clamped to
    /// `min(response ttl, generation_ttl)`. When a marker expires, the next
    /// request draws a fresh random generation, so earlier or in-flight
    /// fills become unreachable and read as safe misses.
    ///
    /// Args:
    ///     ttl: Marker lifetime. Zero means route caching is disabled:
    ///         no request touches the backend, nothing is stored or
    ///         invalidated, and responses carry `x-cache: miss`. A value
    ///         above the backend's portable limit is rejected by the
    ///         backend, so every request bypasses the cache.
    ///
    /// Note: `max-age`/`s-maxage` above `ttl` is capped to `ttl` (default
    /// one hour), as is `default_ttl`.
    ///
    /// Returns:
    ///     Configured layer. A custom [`Cache`] without
    ///     `set_if_absent_with_ttl` makes the layer bypass storage.
    #[must_use]
    pub fn generation_ttl(mut self, ttl: Duration) -> Self {
        self.generation_ttl = ttl;
        if ttl.is_zero() {
            self.flags.fetch_or(NO_MARKERS, Ordering::Release);
        } else {
            self.flags.fetch_and(!NO_MARKERS, Ordering::Release);
        }
        self
    }

    /// Bound the metadata one namespace can create (default
    /// [`DEFAULT_MAX_NEW_TARGETS`]).
    ///
    /// At most `max` new target markers are admitted per namespace in each
    /// `generation_ttl` window, counted when a representation is first
    /// stored for a target, and counted exactly: a marker that would exceed
    /// the budget is never visible. Once the window's budget is spent,
    /// further new targets bypass the cache (`x-cache: miss`) until the
    /// next window; targets that already have a marker keep hitting, and
    /// the layer remembers the spent window locally, so those requests
    /// cost one backend read.
    ///
    /// Windows are `floor(clock / generation_ttl)`. `RedisCache` reads
    /// the Redis server clock inside the admission script (and expires the
    /// counter on that same clock after two windows), so every process
    /// sharing a namespace uses one window whatever its own clock says;
    /// `MemoryCache` uses its own clock. A marker lives one
    /// `generation_ttl`, so live markers were created in at most two
    /// consecutive windows: at most `2 * max` per namespace. A stored
    /// representation can outlive its marker's creation window by up to
    /// another `generation_ttl`, so representations come from at most three
    /// windows: at most `3 * max * v` per namespace, where `v` is the
    /// number of request variants (method, `Accept`, `Accept-Encoding`)
    /// seen per target. Fills still in the origin when their marker ages
    /// out add at most one representation each.
    ///
    /// Zero admits nothing: GET and HEAD requests make no backend calls.
    /// Successful writes still invalidate, which is one backend call each,
    /// because other processes sharing the namespace may have markers.
    ///
    /// The counter lives in the backend, so the bound holds across
    /// processes sharing a namespace, provided the backend does not evict
    /// the counter. Third-party [`Cache`] adapters that do not override
    /// [`Cache::admit_marker`] use the generic sequence, whose window comes
    /// from each process's own clock: processes whose clocks differ by a
    /// large fraction of `generation_ttl` can then each spend a full
    /// budget, up to the number of distinct clock phases times the bound
    /// above. A [`Cache`] without `increment_with_expiry` or
    /// `set_if_absent_with_ttl` cannot enforce the budget, so the layer
    /// stops storing (one warning).
    #[must_use]
    pub fn max_new_targets(mut self, max: u64) -> Self {
        self.max_new_targets = max;
        self
    }

    /// Invalidate every cached representation of one related target URI.
    ///
    /// Args:
    ///     req: Request identifying the target authority, scheme and URI.
    ///
    /// Returns:
    ///     Success after rotating its shared backend generation. Use this
    ///     for application-specific list/detail dependencies after writes.
    ///
    /// # Errors
    /// Invalid context, oversized key or cache backend failure. A failed
    /// invalidation disables this layer to avoid stale local reuse.
    pub async fn invalidate_target(&self, req: &Request) -> CacheResult<()> {
        let policy = self.policy();
        let failure = |_| CacheError::Backend("invalid context".into());
        let context = self.proxies.resolve(req).map_err(failure)?;
        let target = generation::target(req, &policy, context.scheme);
        if target.len() > self.max_key {
            return Err(CacheError::Backend("cache key too large".into()));
        }
        let backend = self.cache.as_ref();
        let result = generation::invalidate(backend, &target, &policy).await;
        if result.is_err() {
            disable(&self.flags);
        }
        result
    }

    fn policy(&self) -> Policy {
        Policy {
            default_ttl: self.default_ttl,
            max_body: self.max_body,
            bypass: Arc::clone(&self.bypass),
            keys: Arc::clone(&self.keys),
            local: Arc::clone(&self.local),
            proxies: self.proxies.clone(),
            flags: Arc::clone(&self.flags),
            max_key: self.max_key,
            max_headers: self.max_headers,
            max_encoded: self.max_encoded,
            generation_ttl: self.generation_ttl,
            max_new_targets: self.max_new_targets,
        }
    }

    /// Also store responses without `Cache-Control: public`, for `ttl` when
    /// they carry no `max-age`. Meant for a layer on a single route (see the
    /// [type docs](RouteCache)). A `ttl` of zero stores nothing.
    #[must_use]
    pub fn default_ttl(mut self, ttl: Duration) -> Self {
        self.default_ttl = Some(ttl);
        self
    }

    /// Bypass the cache for requests carrying `name` (a credential header).
    #[must_use]
    pub fn bypass_header(mut self, name: HeaderName) -> Self {
        Arc::make_mut(&mut self.bypass).push(name);
        self
    }

    /// Store only bodies of at most `bytes` (default
    /// [`DEFAULT_MAX_BODY_BYTES`]).
    #[must_use]
    pub fn max_body_bytes(mut self, bytes: u64) -> Self {
        self.max_body = bytes;
        self
    }
}

/// Per-request view of the layer configuration.
struct Policy {
    default_ttl: Option<Duration>,
    max_body: u64,
    bypass: Arc<Vec<HeaderName>>,
    keys: Arc<generation::Keys>,
    local: Arc<generation::Local>,
    proxies: TrustedProxies,
    flags: Arc<AtomicU8>,
    max_key: usize,
    max_headers: usize,
    max_encoded: usize,
    generation_ttl: Duration,
    max_new_targets: u64,
}

/// Build the cache key from method, scheme, host, path and query, and the
/// keyed headers. Every part is length-prefixed so different requests can
/// never produce the same key.
fn cache_key(req: &Request, scheme: &str) -> String {
    let mut key = String::new();
    push_part(&mut key, req.method().as_str().as_bytes());
    push_part(&mut key, scheme.as_bytes());
    let host = req
        .headers()
        .get(HOST)
        .map(HeaderValue::as_bytes)
        .or_else(|| req.uri().authority().map(|a| a.as_str().as_bytes()))
        .unwrap_or_default();
    push_part(&mut key, &host.to_ascii_lowercase());
    let target = req
        .uri()
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str);
    push_part(&mut key, target.as_bytes());
    for name in &KEYED_HEADERS {
        let values = req.headers().get_all(name);
        key.push_str(&format!("#{}", values.iter().count()));
        for value in values {
            push_part(&mut key, value.as_bytes());
        }
    }
    key
}

/// Append length-prefixed UTF-8 text or hex-encoded non-text bytes.
fn push_part(key: &mut String, bytes: &[u8]) {
    use std::fmt::Write as _;
    match std::str::from_utf8(bytes) {
        Ok(text) => {
            let _ = write!(key, "s{}:{text}", text.len());
        }
        Err(_) => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let _ = write!(key, "x{}:", bytes.len());
            for byte in bytes {
                key.push(char::from(HEX[usize::from(byte >> 4)]));
                key.push(char::from(HEX[usize::from(byte & 15)]));
            }
        }
    }
}

fn disable(flags: &AtomicU8) {
    flags.fetch_or(DISABLED, Ordering::Release);
    tracing::warn!("cache invalidation failed; cache layer disabled");
}

#[cfg(test)]
mod tests;
