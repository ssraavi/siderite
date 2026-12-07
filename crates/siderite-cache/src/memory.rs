//! Process-local LRU cache with per-entry TTL.

type CacheResult<T> = Result<T, CacheError>;

use crate::cache::ttl_millis;
use crate::{Admission, AdmitMarker};
use crate::{Cache, CacheError};
use async_trait::async_trait;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

mod store;
use store::{Entry, Store};

/// Hard byte-admission limits for process-local cache storage.
///
/// Key and value lengths count toward total bytes. Fixed entry/map overhead
/// is additionally bounded by entry capacity; reads clone values and can
/// temporarily allocate outside the stored-byte budget.
#[derive(Debug, Clone, Copy)]
pub struct MemoryCacheLimits {
    /// Total retained key/value bytes (default: 64 MiB).
    pub max_total_bytes: usize,
    /// Maximum bytes in one value (default: 2 MiB).
    pub max_value_bytes: usize,
    /// Maximum bytes in one key (default: 4 KiB).
    pub max_key_bytes: usize,
}

impl Default for MemoryCacheLimits {
    fn default() -> Self {
        Self {
            max_total_bytes: 64 * 1024 * 1024,
            max_value_bytes: 2 * 1024 * 1024,
            max_key_bytes: 4096,
        }
    }
}

/// In-memory LRU cache with per-entry time-to-live.
///
/// Cloning shares the same map. A poisoned mutex is recovered (`into_inner`)
/// so a panic in one caller does not disable the cache. `capacity` of `0` is
/// treated as `1`. Retained key/value bytes are bounded by
/// [`MemoryCacheLimits`]; writes beyond admission limits fail explicitly.
/// Expiry is lazy on access; pressure evicts LRU entries without full scans.
///
/// [`set_if_absent_with_ttl`](Cache::set_if_absent_with_ttl) is atomic: the
/// check, deadline and insertion happen under one lock acquisition. TTLs
/// round up to whole milliseconds and zero is [`CacheError::InvalidTtl`].
///
/// [`increment`](Cache::increment) matches Redis `INCRBY`: a missing or
/// expired key starts at `0`, the stored form is a decimal integer, and a
/// non-integer value is [`CacheError::NotInteger`].
#[derive(Clone)]
pub struct MemoryCache {
    inner: Arc<Mutex<Store>>,
}

impl std::fmt::Debug for MemoryCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("MemoryCache")
            .field("len", &inner.len())
            .field("capacity", &inner.cap())
            .field("stored_bytes", &inner.bytes)
            .field("byte_limits", &inner.limits)
            .finish()
    }
}

impl MemoryCache {
    /// Bound the cache to at most `capacity` live entries (minimum 1).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self::build(capacity, MemoryCacheLimits::default())
    }

    /// Configure entry count and retained key/value byte budgets.
    ///
    /// Args:
    ///     n: Maximum entry count, with zero treated as one.
    ///     lim: Positive key/value/total byte limits.
    ///
    /// Returns:
    ///     Cache with size-aware LRU eviction and hard write admission.
    ///
    /// # Errors
    /// Invalid zero limits or key/value maxima above the total budget.
    pub fn with_limits(n: usize, lim: MemoryCacheLimits) -> CacheResult<Self> {
        if lim.max_total_bytes == 0
            || lim.max_key_bytes == 0
            || lim.max_value_bytes == 0
            || lim.max_key_bytes > lim.max_total_bytes
            || lim.max_value_bytes > lim.max_total_bytes
        {
            return Err(CacheError::InvalidLimits);
        }
        Ok(Self::build(n, lim))
    }

    fn build(capacity: usize, limits: MemoryCacheLimits) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Store::new(capacity, limits))),
        }
    }

    /// Retained key and value bytes currently counted against
    /// [`MemoryCacheLimits::max_total_bytes`].
    ///
    /// Expired entries still count until they are touched or evicted.
    #[must_use]
    pub fn stored_bytes(&self) -> usize {
        self.lock().bytes
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn expires_at(ttl: Option<Duration>) -> Result<Option<Instant>, CacheError> {
    match ttl {
        Some(ttl) => Instant::now()
            .checked_add(ttl)
            .map(Some)
            .ok_or(CacheError::InvalidTtl),
        None => Ok(None),
    }
}

/// Redis `INCRBY` accepts an optional ASCII minus and one or more digits.
fn parse_incr_int(bytes: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.is_empty() {
        return None;
    }
    let digits = match text.as_bytes()[0] {
        b'-' => &text.as_bytes()[1..],
        b'0'..=b'9' => text.as_bytes(),
        _ => return None,
    };
    if digits.is_empty() || !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl MemoryCache {
    /// Increment under one lock; `expiry` applies only to a key that has
    /// no deadline (new, or live without one).
    fn incr_locked(&self, key: &str, by: i64, expiry: Option<Duration>) -> CacheResult<i64> {
        let mut cache = self.lock();
        let now = Instant::now();
        if cache.peek(key).is_some_and(|entry| entry.is_expired(now)) {
            cache.pop(key);
        }
        let invalid = || CacheError::NotInteger {
            key: key.to_owned(),
        };
        let (next, deadline) = match cache.get(key) {
            Some(entry) => {
                let current = parse_incr_int(&entry.value).ok_or_else(invalid)?;
                let next = current.checked_add(by).ok_or_else(invalid)?;
                (next, entry.expires_at)
            }
            None => (by, None),
        };
        let deadline = match (deadline, expiry) {
            (None, Some(ttl)) => Some(now.checked_add(ttl).ok_or(CacheError::InvalidTtl)?),
            (existing, _) => existing,
        };
        cache.put(
            key.to_owned(),
            Entry {
                value: next.to_string().into_bytes(),
                expires_at: deadline,
            },
        )?;
        Ok(next)
    }
}

#[async_trait]
impl Cache for MemoryCache {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, CacheError> {
        let mut cache = self.lock();
        let now = Instant::now();
        let expired = cache.peek(key).is_some_and(|e| e.is_expired(now));
        if expired {
            cache.pop(key);
            return Ok(None);
        }
        Ok(cache.get(key).map(|entry| entry.value.clone()))
    }

    async fn set(
        &self,
        key: &str,
        value: Vec<u8>,
        ttl: Option<Duration>,
    ) -> Result<(), CacheError> {
        let mut cache = self.lock();
        cache.put(
            key.to_owned(),
            Entry {
                value,
                expires_at: expires_at(ttl)?,
            },
        )
    }

    async fn set_if_absent(&self, key: &str, v: Vec<u8>) -> CacheResult<bool> {
        let mut cache = self.lock();
        let now = Instant::now();
        if cache.peek(key).is_some_and(|entry| !entry.is_expired(now)) {
            return Ok(false);
        }
        cache.put(
            key.to_owned(),
            Entry {
                value: v,
                expires_at: None,
            },
        )?;
        Ok(true)
    }

    async fn set_if_absent_with_ttl(
        &self,
        key: &str,
        value: Vec<u8>,
        ttl: Duration,
    ) -> CacheResult<bool> {
        let ttl = Duration::from_millis(ttl_millis(ttl)?);
        // One lock section: liveness check, deadline and insertion share a
        // single clock reading, so no creator can observe a half-state.
        let mut cache = self.lock();
        let now = Instant::now();
        if cache.peek(key).is_some_and(|entry| !entry.is_expired(now)) {
            return Ok(false);
        }
        let deadline = now.checked_add(ttl).ok_or(CacheError::InvalidTtl)?;
        cache.put(
            key.to_owned(),
            Entry {
                value,
                expires_at: Some(deadline),
            },
        )?;
        Ok(true)
    }

    async fn delete(&self, key: &str) -> Result<bool, CacheError> {
        let mut cache = self.lock();
        let now = Instant::now();
        match cache.peek(key) {
            Some(entry) if entry.is_expired(now) => {
                cache.pop(key);
                Ok(false)
            }
            Some(_) => {
                cache.pop(key);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn increment(&self, key: &str, by: i64) -> Result<i64, CacheError> {
        self.incr_locked(key, by, None)
    }

    async fn increment_with_expiry(
        &self,
        key: &str,
        by: i64,
        ttl: Duration,
    ) -> Result<i64, CacheError> {
        let ttl = Duration::from_millis(ttl_millis(ttl)?);
        self.incr_locked(key, by, Some(ttl))
    }

    async fn clear(&self) -> Result<(), CacheError> {
        self.lock().clear();
        Ok(())
    }

    async fn admit_marker(&self, req: &AdmitMarker<'_>) -> CacheResult<Admission> {
        let window = Duration::from_millis(ttl_millis(req.window)?);
        let counter_ttl = window.checked_mul(2).ok_or(CacheError::InvalidTtl)?;
        let mut cache = self.lock();
        let now = Instant::now();
        let epoch = cache.live(req.epoch_key, now);
        if epoch.is_none_or(|current| current != req.epoch) {
            return Ok(Admission::Stale);
        }
        if let Some(live) = cache.live(req.marker, now) {
            return Ok(Admission::Marker(live.to_vec()));
        }
        // The window comes from this cache's own clock (one process).
        let ms = window.as_millis().max(1);
        let elapsed = now.saturating_duration_since(cache.started).as_millis();
        let counter = format!("{}{}", req.budget_prefix, elapsed / ms);
        let used = match cache.live(&counter, now) {
            Some(value) => parse_incr_int(value).ok_or_else(|| CacheError::NotInteger {
                key: counter.clone(),
            })?,
            None => 0,
        };
        let used = u64::try_from(used).unwrap_or(u64::MAX);
        if used >= req.max_new {
            let left = u64::try_from(ms - elapsed % ms).unwrap_or(u64::MAX);
            let resets_in = Duration::from_millis(left);
            return Ok(Admission::Exhausted { resets_in });
        }
        let counted = Entry {
            value: (used + 1).to_string().into_bytes(),
            expires_at: Some(now.checked_add(counter_ttl).ok_or(CacheError::InvalidTtl)?),
        };
        // Keep the live counter's deadline: only a new counter gets one.
        let counted = match cache.peek(&counter) {
            Some(old) if !old.is_expired(now) => Entry {
                expires_at: old.expires_at,
                ..counted
            },
            _ => counted,
        };
        let deadline = now.checked_add(window).ok_or(CacheError::InvalidTtl)?;
        let marker = Entry {
            value: req.token.to_vec(),
            expires_at: Some(deadline),
        };
        // Marker first: a refused marker must not consume budget.
        cache.put(req.marker.to_owned(), marker)?;
        if let Err(error) = cache.put(counter, counted) {
            cache.pop(req.marker);
            return Err(error);
        }
        Ok(Admission::Marker(req.token.to_vec()))
    }

    async fn invalidate_marker(
        &self,
        marker: &str,
        epoch_key: &str,
        epoch: &[u8],
        ttl: Duration,
    ) -> CacheResult<()> {
        let ttl = Duration::from_millis(ttl_millis(ttl)?);
        let mut cache = self.lock();
        let deadline = Instant::now().checked_add(ttl);
        let deadline = deadline.ok_or(CacheError::InvalidTtl)?;
        let entry = Entry {
            value: epoch.to_vec(),
            expires_at: Some(deadline),
        };
        // Marker first: a refused epoch put cannot leave the marker.
        cache.pop(marker);
        cache.put(epoch_key.to_owned(), entry)?;
        Ok(())
    }
}

#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod tests;
