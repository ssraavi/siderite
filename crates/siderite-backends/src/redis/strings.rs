//! String, JSON, and key lifetime commands.

use super::{RedisError, RedisStore, Ttl, as_count, optional_ttl, optional_utf8, required_ttl};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::time::Duration;

impl RedisStore {
    /// `GET`. `Ok(None)` when the key is absent.
    ///
    /// # Errors
    /// Connection, command, or UTF-8 decode errors. A wrong-type key is a
    /// command error.
    pub async fn get(&self, key: &str) -> Result<Option<String>, RedisError> {
        let raw: Option<Vec<u8>> = self.query(redis::cmd("GET").arg(self.key(key))).await?;
        optional_utf8(key, raw)
    }

    /// `SET`. A `None` TTL stores the key without expiry and clears its
    /// previous expiry.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `ttl` is below 1ms or above `i64::MAX / 2` milliseconds,
    /// before any command is sent. Otherwise connection or command errors.
    pub async fn set(
        &self,
        key: &str,
        value: &str,
        ttl: Option<Duration>,
    ) -> Result<(), RedisError> {
        let px = optional_ttl(ttl)?;
        let wrote = self.set_raw(key, value, px, false).await?;
        if wrote {
            Ok(())
        } else {
            Err(RedisError::Command(format!(
                "SET `{key}` returned a nil reply"
            )))
        }
    }

    /// `SET key value NX`. `Ok(true)` when this call created the key.
    ///
    /// An existing key is left unchanged, including its expiry. This form does
    /// not set a TTL; use [`set`](Self::set) or [`expire`](Self::expire), or a
    /// [`pipeline`](Self::pipeline) `SET` with `NX` and `PX`, when the new key
    /// must expire.
    ///
    /// # Errors
    /// Connection or command errors.
    pub async fn set_nx(&self, key: &str, value: &str) -> Result<bool, RedisError> {
        self.set_raw(key, value, None, true).await
    }

    /// `SET key value NX PX ms` as one command. `Ok(true)` when this call
    /// created the key; an existing key keeps its value and expiry.
    ///
    /// Creation and expiry are one atomic server step: no observer sees the
    /// key without its TTL, and dropping the returned future either sends the
    /// whole command or none of it. `ttl` is truncated to whole milliseconds.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `ttl` is below 1ms or above
    /// `i64::MAX / 2` milliseconds, before any command is sent. Otherwise connection or
    /// command errors.
    pub async fn set_nx_px(
        &self,
        key: &str,
        value: &str,
        ttl: Duration,
    ) -> Result<bool, RedisError> {
        let px = required_ttl(ttl)?;
        self.set_raw(key, value, Some(px), true).await
    }

    /// `DEL` for one logical key. The number is `1` when the key was removed and `0` otherwise.
    ///
    /// # Errors
    /// Connection or command errors.
    pub async fn del(&self, key: &str) -> Result<u64, RedisError> {
        let removed: i64 = self.query(redis::cmd("DEL").arg(self.key(key))).await?;
        as_count(removed)
    }

    /// `EXISTS` for one logical key.
    ///
    /// # Errors
    /// Connection or command errors.
    pub async fn exists(&self, key: &str) -> Result<bool, RedisError> {
        let n: i64 = self.query(redis::cmd("EXISTS").arg(self.key(key))).await?;
        Ok(n != 0)
    }

    /// `PEXPIRE`. `Ok(false)` when the key does not exist.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `ttl` is below 1ms or too large, before any
    /// command is sent. Otherwise connection or command errors.
    pub async fn expire(&self, key: &str, ttl: Duration) -> Result<bool, RedisError> {
        let ms = required_ttl(ttl)?;
        let n: i64 = self
            .query(redis::cmd("PEXPIRE").arg(self.key(key)).arg(ms))
            .await?;
        Ok(n != 0)
    }

    /// `PTTL`.
    ///
    /// # Errors
    /// Connection or command errors, including an unexpected numeric reply.
    pub async fn ttl(&self, key: &str) -> Result<Ttl, RedisError> {
        let ms: i64 = self.query(redis::cmd("PTTL").arg(self.key(key))).await?;
        match ms {
            -2 => Ok(Ttl::Missing),
            -1 => Ok(Ttl::Persistent),
            0.. => Ok(Ttl::ExpiresIn(Duration::from_millis(
                u64::try_from(ms)
                    .map_err(|_| RedisError::Command(format!("PTTL `{key}` overflowed: {ms}")))?,
            ))),
            other => Err(RedisError::Command(format!(
                "unexpected PTTL reply for `{key}`: {other}"
            ))),
        }
    }

    /// `INCRBY`. Creates the key at zero first when it is absent. `by` may be negative.
    ///
    /// # Errors
    /// Connection or command errors (the value is not an integer, or it would overflow).
    pub async fn incr_by(&self, key: &str, by: i64) -> Result<i64, RedisError> {
        self.query(redis::cmd("INCRBY").arg(self.key(key)).arg(by))
            .await
    }

    /// `GET` decoded as JSON. `Ok(None)` when the key is absent.
    ///
    /// A stored JSON `null` is `Ok(Some)` when `T` accepts null, and a decode
    /// error when it does not.
    ///
    /// # Errors
    /// [`RedisError::Decode`] when the bytes are not UTF-8 or not JSON of type `T`.
    /// Connection and command errors from [`get`](Self::get).
    pub async fn get_json<T>(&self, key: &str) -> Result<Option<T>, RedisError>
    where
        T: DeserializeOwned,
    {
        let Some(raw) = self.get(key).await? else {
            return Ok(None);
        };
        serde_json::from_str(&raw)
            .map(Some)
            .map_err(|err| RedisError::Decode {
                key: key.to_owned(),
                reason: format!("invalid JSON: {err}"),
            })
    }

    /// `SET` of `value` encoded as compact JSON.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `value` cannot be serialized or `ttl` is not
    /// acceptable, before any command is sent. Otherwise the errors of [`set`](Self::set).
    pub async fn set_json<T>(
        &self,
        key: &str,
        value: &T,
        ttl: Option<Duration>,
    ) -> Result<(), RedisError>
    where
        T: Serialize,
    {
        let px = optional_ttl(ttl)?;
        let json = serde_json::to_string(value).map_err(|err| {
            RedisError::Invalid(format!("cannot serialize JSON for `{key}`: {err}"))
        })?;
        let wrote = self.set_raw(key, &json, px, false).await?;
        if wrote {
            Ok(())
        } else {
            Err(RedisError::Command(format!(
                "SET `{key}` returned a nil reply"
            )))
        }
    }

    async fn set_raw(
        &self,
        key: &str,
        value: &str,
        px: Option<u64>,
        nx: bool,
    ) -> Result<bool, RedisError> {
        let mut cmd = redis::cmd("SET");
        cmd.arg(self.key(key)).arg(value);
        if let Some(ms) = px {
            cmd.arg("PX").arg(ms);
        }
        if nx {
            cmd.arg("NX");
        }
        let reply: redis::Value = self.query(&cmd).await?;
        match reply {
            redis::Value::Nil => Ok(false),
            redis::Value::SimpleString(ref status) if status == "OK" => Ok(true),
            redis::Value::Okay => Ok(true),
            other => Err(RedisError::Command(format!(
                "unexpected SET reply for `{key}`: {other:?}"
            ))),
        }
    }
}
