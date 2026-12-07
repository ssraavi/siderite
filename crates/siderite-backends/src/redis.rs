//! Redis key, hash and set store.
//!
//! [`RedisStore`] wraps a cloneable [`redis::aio::ConnectionManager`]. It is a
//! specialised data API: relational plans are executed by the SQLite and
//! PostgreSQL adapters. [`RedisStore::capabilities`] rejects every relational
//! [`Feature`] before any I/O.
//!
//! Keys are strings. A prefix (for example `"cache:"`) is prepended as-is, so
//! include the separator in the prefix when one is wanted. Values are UTF-8.
//! Time-to-live is expressed in milliseconds (`PX` / `PEXPIRE` / `PTTL`); a
//! duration below one millisecond is rejected before a command is sent.
//!
//! ```
//! use siderite_backends::redis::RedisStore;
//! use siderite_orm::{BackendKind, Feature, OrmError};
//!
//! let err = RedisStore::require(Feature::Joins).unwrap_err();
//! assert!(matches!(
//!     OrmError::from(err),
//!     OrmError::Capability(siderite_orm::BackendCapabilityError::Unsupported {
//!         backend: BackendKind::Redis,
//!         feature: Feature::Joins,
//!     })
//! ));
//! ```

mod collections;
mod scripts;
mod strings;
pub use scripts::{MarkerAdmission, MarkerReply};

use std::time::Duration;

use siderite_orm::{
    BackendCapabilities, BackendCapabilityError, BackendError, Feature, OrmError, QueryError,
};
use thiserror::Error;

/// Largest TTL accepted, in milliseconds (`i64::MAX / 2`).
///
/// Redis rejects a relative TTL whose absolute deadline (now plus the TTL)
/// overflows a signed 64-bit millisecond count. Half of `i64::MAX` leaves
/// room for any realistic clock value, so it is validated up front.
const MAX_TTL_MS: u64 = (i64::MAX / 2) as u64;

/// Failure from [`RedisStore`].
///
/// Converts into [`OrmError`]: connection and command failures become
/// [`BackendError`], JSON and UTF-8 problems become [`QueryError::Decode`],
/// rejected arguments become [`QueryError::InvalidPlan`], and capability
/// mismatches stay [`BackendCapabilityError`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RedisError {
    /// The URL was rejected or the connection could not be established.
    #[error("redis connection error: {0}")]
    Connection(String),
    /// Redis rejected a command, or the reply was not the one this client expects.
    #[error("redis error: {0}")]
    Command(String),
    /// A stored value was not valid UTF-8 or JSON.
    #[error("cannot decode redis value `{key}`: {reason}")]
    Decode {
        /// Logical key (without applying a second prefix).
        key: String,
        /// What was wrong with the bytes.
        reason: String,
    },
    /// The call was refused before any command was sent.
    #[error("{0}")]
    Invalid(String),
    /// A relational feature Redis does not provide.
    #[error(transparent)]
    Capability(#[from] BackendCapabilityError),
}

impl From<redis::RedisError> for RedisError {
    fn from(err: redis::RedisError) -> Self {
        match err.kind() {
            redis::ErrorKind::Io
            | redis::ErrorKind::Client
            | redis::ErrorKind::AuthenticationFailed
            | redis::ErrorKind::InvalidClientConfig
            | redis::ErrorKind::ClusterConnectionNotFound
            | redis::ErrorKind::MasterNameNotFoundBySentinel
            | redis::ErrorKind::NoValidReplicasFoundBySentinel
            | redis::ErrorKind::EmptySentinelList => Self::Connection(err.to_string()),
            _ => Self::Command(err.to_string()),
        }
    }
}

impl From<RedisError> for OrmError {
    fn from(err: RedisError) -> Self {
        match err {
            RedisError::Connection(message) => Self::Backend(BackendError::Connection(message)),
            RedisError::Command(message) => Self::Backend(BackendError::Database(message)),
            RedisError::Decode { key, reason } => Self::Query(QueryError::Decode {
                column: key,
                reason,
            }),
            RedisError::Invalid(message) => Self::Query(QueryError::InvalidPlan(message)),
            RedisError::Capability(err) => Self::Capability(err),
        }
    }
}

/// Remaining lifetime of a key, from `PTTL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ttl {
    /// The key does not exist (`PTTL` returned -2).
    Missing,
    /// The key exists and has no expiry (`PTTL` returned -1).
    Persistent,
    /// Milliseconds Redis still has left on the key.
    ExpiresIn(Duration),
}

/// Cloneable Redis client.
///
/// Cloning copies the prefix and an `Arc` inside [`redis::aio::ConnectionManager`];
/// it does not open another TCP connection. Commands issued on any clone share
/// that multiplexed connection and the database selected by the URL.
#[derive(Clone)]
pub struct RedisStore {
    manager: redis::aio::ConnectionManager,
    prefix: String,
}

impl std::fmt::Debug for RedisStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisStore")
            .field("prefix", &self.prefix)
            .field("database", &self.database())
            .finish()
    }
}

impl RedisStore {
    /// Capabilities of this adapter.
    ///
    /// The value does not depend on a connection. Checking it never performs I/O.
    pub fn capabilities() -> BackendCapabilities {
        BackendCapabilities::redis()
    }

    /// Reject `feature` when Redis cannot honour it.
    ///
    /// No connection is used. Isolation levels, savepoints, joins, row locking
    /// and the other relational [`Feature`]s all fail here.
    ///
    /// # Errors
    /// [`RedisError::Capability`] when `feature` is not supported.
    pub fn require(feature: Feature) -> Result<(), RedisError> {
        Self::capabilities().require(feature).map_err(Into::into)
    }

    /// Open `url` (for example `redis://127.0.0.1:6379/15`) with an empty prefix.
    ///
    /// The path selects the database. Database `15` is the one the live tests use.
    ///
    /// # Errors
    /// [`RedisError::Connection`] when the URL is invalid or the server cannot be reached.
    pub async fn connect(url: &str) -> Result<Self, RedisError> {
        let client = redis::Client::open(url)?;
        Self::connect_with(client, redis::aio::ConnectionManagerConfig::new()).await
    }

    /// Connect a configured client, including custom TLS trust roots.
    ///
    /// Args:
    ///     client: Driver client with transport, certificate and DB policy.
    ///     config: Retry, timeout and multiplexed admission limits.
    ///
    /// Returns:
    ///     Connected store with an empty key prefix.
    ///
    /// # Errors
    /// Connection, authentication or certificate verification failure.
    pub async fn connect_with(
        client: redis::Client,
        config: redis::aio::ConnectionManagerConfig,
    ) -> Result<Self, RedisError> {
        let manager = redis::aio::ConnectionManager::new_with_config(client, config).await?;
        Ok(Self {
            manager,
            prefix: String::new(),
        })
    }

    /// Clone this client with `prefix` replacing the current namespace.
    ///
    /// The prefix is concatenated in front of every logical key. It is not
    /// appended to the previous prefix. `"app:"` turns `"user"` into `"app:user"`.
    /// An empty prefix stores logical keys unchanged.
    pub fn with_prefix(&self, prefix: impl Into<String>) -> Self {
        Self {
            manager: self.manager.clone(),
            prefix: prefix.into(),
        }
    }

    /// Namespace prepended to logical keys.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Physical key stored in Redis for the logical `key`.
    pub fn key(&self, key: &str) -> String {
        prefixed_key(&self.prefix, key)
    }

    /// Database index selected by the connection URL.
    ///
    /// This is the index the client was configured with. It is not a live `SELECT`.
    pub fn database(&self) -> i64 {
        redis::aio::ConnectionLike::get_db(&self.manager)
    }

    /// Run `build` inside one atomic `MULTI`/`EXEC`.
    ///
    /// `build` receives a [`redis::Pipeline`] already switched to atomic mode.
    /// Keys are not prefixed for these raw commands: pass them through [`key`](Self::key).
    /// Replies decode as `T`, one element per command that was not ignored, in order.
    ///
    /// Redis runs the queued commands with no other client's commands interleaved.
    /// That is not a SQL transaction. A command that fails while `EXEC` is running
    /// does not roll back earlier commands in the same batch. A command Redis
    /// rejects while queueing (wrong arity, unknown command) aborts the whole
    /// batch, and none of it is applied. There are no savepoints and no isolation
    /// levels; ask [`require`](Self::require) before building a pipeline that
    /// would need them.
    ///
    /// # Errors
    /// Connection or command errors, including `EXECABORT` and a reply shape `T` cannot decode.
    pub async fn pipeline<T, F>(&self, build: F) -> Result<T, RedisError>
    where
        T: redis::FromRedisValue,
        F: FnOnce(&mut redis::Pipeline),
    {
        let mut pipe = redis::pipe();
        build(pipe.atomic());
        let mut conn = self.manager.clone();
        pipe.query_async(&mut conn).await.map_err(RedisError::from)
    }

    /// Delete every key in this namespace with `SCAN` and `DEL`.
    ///
    /// The match pattern is the prefix with glob metacharacters escaped, then
    /// `*`. An empty prefix is refused so this cannot wipe a database. This
    /// method never sends `FLUSHDB` or `FLUSHALL`.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when the prefix is empty, before any command is
    /// sent. Otherwise connection or command errors.
    pub async fn delete_namespace(&self) -> Result<u64, RedisError> {
        if self.prefix.is_empty() {
            return Err(RedisError::Invalid(
                "refusing to delete keys when the prefix is empty; this would match every key"
                    .into(),
            ));
        }
        let pattern = format!("{}*", glob_literal(&self.prefix));
        let mut cursor = "0".to_owned();
        let mut deleted = 0u64;
        loop {
            let (next, keys): (String, Vec<Vec<u8>>) = self
                .query(
                    redis::cmd("SCAN")
                        .arg(&cursor)
                        .arg("MATCH")
                        .arg(&pattern)
                        .arg("COUNT")
                        .arg(200u32),
                )
                .await?;
            if !keys.is_empty() {
                let mut cmd = redis::cmd("DEL");
                for key in &keys {
                    cmd.arg(key);
                }
                deleted += as_count(self.query(&cmd).await?)?;
            }
            if next == "0" {
                break;
            }
            cursor = next;
        }
        Ok(deleted)
    }

    async fn query<T>(&self, cmd: &redis::Cmd) -> Result<T, RedisError>
    where
        T: redis::FromRedisValue,
    {
        let mut conn = self.manager.clone();
        cmd.query_async(&mut conn).await.map_err(RedisError::from)
    }
}

fn prefixed_key(prefix: &str, key: &str) -> String {
    let mut full = String::with_capacity(prefix.len() + key.len());
    full.push_str(prefix);
    full.push_str(key);
    full
}

/// Escape `*`, `?`, `[` and `\` so `SCAN MATCH` treats `prefix` as a literal.
fn glob_literal(prefix: &str) -> String {
    let mut out = String::with_capacity(prefix.len());
    for ch in prefix.chars() {
        if matches!(ch, '*' | '?' | '[' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn optional_ttl(ttl: Option<Duration>) -> Result<Option<u64>, RedisError> {
    ttl.map(required_ttl).transpose()
}

fn required_ttl(ttl: Duration) -> Result<u64, RedisError> {
    let ms = ttl.as_millis();
    let Ok(ms) = u64::try_from(ms) else {
        return Err(ttl_rejected());
    };
    if ms == 0 || ms > MAX_TTL_MS {
        return Err(ttl_rejected());
    }
    Ok(ms)
}

fn ttl_rejected() -> RedisError {
    RedisError::Invalid(
        "redis TTL must be between 1 millisecond and i64::MAX / 2 milliseconds".into(),
    )
}

fn as_count(n: i64) -> Result<u64, RedisError> {
    u64::try_from(n).map_err(|_| RedisError::Command(format!("negative count from redis: {n}")))
}

fn decode_utf8(key: &str, bytes: Vec<u8>) -> Result<String, RedisError> {
    String::from_utf8(bytes).map_err(|err| RedisError::Decode {
        key: key.to_owned(),
        reason: format!("value is not UTF-8: {err}"),
    })
}

fn optional_utf8(key: &str, bytes: Option<Vec<u8>>) -> Result<Option<String>, RedisError> {
    bytes.map(|value| decode_utf8(key, value)).transpose()
}

#[cfg(test)]
mod tests;
