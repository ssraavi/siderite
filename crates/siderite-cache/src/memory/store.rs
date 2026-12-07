//! LRU entries and retained-byte accounting.

use super::MemoryCacheLimits;
use crate::CacheError;
use lru::LruCache;
use std::num::NonZeroUsize;
use std::ops::{Deref, DerefMut};
use std::time::Instant;

pub(super) struct Store {
    entries: LruCache<String, Entry>,
    pub(super) bytes: usize,
    pub(super) limits: MemoryCacheLimits,
    /// Origin of the budget windows (this cache's own clock).
    pub(super) started: Instant,
}

impl Deref for Store {
    type Target = LruCache<String, Entry>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl DerefMut for Store {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.entries
    }
}

impl Store {
    pub(super) fn new(capacity: usize, limits: MemoryCacheLimits) -> Self {
        let size = NonZeroUsize::new(capacity.max(1));
        let cap = size.unwrap_or(NonZeroUsize::MIN);
        Self {
            entries: LruCache::new(cap),
            bytes: 0,
            limits,
            started: Instant::now(),
        }
    }

    /// The live value at `key`, refreshing its LRU position.
    pub(super) fn live(&mut self, key: &str, now: Instant) -> Option<&[u8]> {
        if self.entries.peek(key).is_some_and(|e| e.is_expired(now)) {
            self.pop(key);
            return None;
        }
        self.entries.get(key).map(|entry| entry.value.as_slice())
    }

    pub(super) fn pop(&mut self, key: &str) -> Option<Entry> {
        let (key, entry) = self.entries.pop_entry(key)?;
        self.bytes -= key.len() + entry.value.len();
        Some(entry)
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub(super) fn put(&mut self, key: String, entry: Entry) -> Result<(), CacheError> {
        let limits = self.limits;
        let size = key
            .len()
            .checked_add(entry.value.len())
            .ok_or(CacheError::SizeLimit)?;
        if key.len() > limits.max_key_bytes
            || entry.value.len() > limits.max_value_bytes
            || size > limits.max_total_bytes
        {
            return Err(CacheError::SizeLimit);
        }
        self.pop(&key);
        while self.bytes > limits.max_total_bytes - size
            || self.entries.len() >= self.entries.cap().get()
        {
            let Some((key, entry)) = self.entries.pop_lru() else {
                break;
            };
            self.bytes -= key.len() + entry.value.len();
        }
        self.bytes += size;
        self.entries.put(key, entry);
        Ok(())
    }
}

pub(super) struct Entry {
    pub(super) value: Vec<u8>,
    pub(super) expires_at: Option<Instant>,
}

impl Entry {
    pub(super) fn is_expired(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|deadline| deadline <= now)
    }
}
