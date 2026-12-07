//! Hash and set commands.

use super::{RedisError, RedisStore, as_count, decode_utf8, optional_utf8};
use std::collections::{HashMap, HashSet};

impl RedisStore {
    /// `HGET`. `Ok(None)` when the key or field is absent.
    ///
    /// # Errors
    /// Connection, command, or UTF-8 decode errors.
    pub async fn hget(&self, key: &str, field: &str) -> Result<Option<String>, RedisError> {
        let raw: Option<Vec<u8>> = self
            .query(redis::cmd("HGET").arg(self.key(key)).arg(field))
            .await?;
        optional_utf8(key, raw)
    }

    /// `HSET` of one field. Returns how many fields were newly created (`0` when updated).
    ///
    /// # Errors
    /// Connection or command errors.
    pub async fn hset(&self, key: &str, field: &str, value: &str) -> Result<u64, RedisError> {
        let n: i64 = self
            .query(redis::cmd("HSET").arg(self.key(key)).arg(field).arg(value))
            .await?;
        as_count(n)
    }

    /// `HSET` of many fields in one command. Returns how many fields were newly created.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `fields` is empty, before any command is sent.
    /// Otherwise connection or command errors.
    pub async fn hset_many<I, F, V>(&self, key: &str, fields: I) -> Result<u64, RedisError>
    where
        I: IntoIterator<Item = (F, V)>,
        F: AsRef<str>,
        V: AsRef<str>,
    {
        let fields = collect_pairs(fields, "hset_many requires at least one field")?;
        let mut cmd = redis::cmd("HSET");
        cmd.arg(self.key(key));
        for (field, value) in &fields {
            cmd.arg(field).arg(value);
        }
        as_count(self.query(&cmd).await?)
    }

    /// `HGETALL`. An absent key is an empty map, which is how Redis replies.
    ///
    /// Field order is not significant.
    ///
    /// # Errors
    /// Connection, command, or UTF-8 decode errors.
    pub async fn hgetall(&self, key: &str) -> Result<HashMap<String, String>, RedisError> {
        let raw: Vec<(Vec<u8>, Vec<u8>)> =
            self.query(redis::cmd("HGETALL").arg(self.key(key))).await?;
        let mut out = HashMap::with_capacity(raw.len());
        for (field, value) in raw {
            out.insert(decode_utf8(key, field)?, decode_utf8(key, value)?);
        }
        Ok(out)
    }

    /// `HDEL`. Returns how many of `fields` were removed.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `fields` is empty, before any command is sent.
    /// Otherwise connection or command errors.
    pub async fn hdel<I, F>(&self, key: &str, fields: I) -> Result<u64, RedisError>
    where
        I: IntoIterator<Item = F>,
        F: AsRef<str>,
    {
        let fields = collect_strings(fields, "hdel requires at least one field")?;
        let mut cmd = redis::cmd("HDEL");
        cmd.arg(self.key(key));
        for field in &fields {
            cmd.arg(field);
        }
        as_count(self.query(&cmd).await?)
    }

    /// `SADD`. Returns how many of `members` were newly inserted.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `members` is empty, before any command is sent.
    /// Otherwise connection or command errors.
    pub async fn sadd<I, M>(&self, key: &str, members: I) -> Result<u64, RedisError>
    where
        I: IntoIterator<Item = M>,
        M: AsRef<str>,
    {
        self.set_op("SADD", "sadd requires at least one member", key, members)
            .await
    }

    /// `SREM`. Returns how many of `members` were removed.
    ///
    /// # Errors
    /// [`RedisError::Invalid`] when `members` is empty, before any command is sent.
    /// Otherwise connection or command errors.
    pub async fn srem<I, M>(&self, key: &str, members: I) -> Result<u64, RedisError>
    where
        I: IntoIterator<Item = M>,
        M: AsRef<str>,
    {
        self.set_op("SREM", "srem requires at least one member", key, members)
            .await
    }

    /// `SMEMBERS`. An absent key is an empty set.
    ///
    /// # Errors
    /// Connection, command, or UTF-8 decode errors.
    pub async fn smembers(&self, key: &str) -> Result<HashSet<String>, RedisError> {
        let raw: Vec<Vec<u8>> = self
            .query(redis::cmd("SMEMBERS").arg(self.key(key)))
            .await?;
        raw.into_iter()
            .map(|bytes| decode_utf8(key, bytes))
            .collect()
    }

    /// `SISMEMBER`.
    ///
    /// # Errors
    /// Connection or command errors.
    pub async fn sismember(&self, key: &str, member: &str) -> Result<bool, RedisError> {
        let n: i64 = self
            .query(redis::cmd("SISMEMBER").arg(self.key(key)).arg(member))
            .await?;
        Ok(n != 0)
    }

    async fn set_op<I, M>(
        &self,
        command: &str,
        empty: &str,
        key: &str,
        members: I,
    ) -> Result<u64, RedisError>
    where
        I: IntoIterator<Item = M>,
        M: AsRef<str>,
    {
        let members = collect_strings(members, empty)?;
        let mut cmd = redis::cmd(command);
        cmd.arg(self.key(key));
        for member in &members {
            cmd.arg(member);
        }
        as_count(self.query(&cmd).await?)
    }
}

fn collect_strings<I, S>(items: I, empty: &str) -> Result<Vec<String>, RedisError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = items
        .into_iter()
        .map(|item| item.as_ref().to_owned())
        .collect();
    if items.is_empty() {
        Err(RedisError::Invalid(empty.to_owned()))
    } else {
        Ok(items)
    }
}

fn collect_pairs<I, F, V>(pairs: I, empty: &str) -> Result<Vec<(String, String)>, RedisError>
where
    I: IntoIterator<Item = (F, V)>,
    F: AsRef<str>,
    V: AsRef<str>,
{
    let pairs: Vec<(String, String)> = pairs
        .into_iter()
        .map(|(field, value)| (field.as_ref().to_owned(), value.as_ref().to_owned()))
        .collect();
    if pairs.is_empty() {
        Err(RedisError::Invalid(empty.to_owned()))
    } else {
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_argument_lists_are_rejected_without_a_command() {
        let err = collect_strings(Vec::<&str>::new(), "sadd requires at least one member");
        assert!(matches!(err, Err(RedisError::Invalid(_))));
        let err = collect_pairs(
            Vec::<(&str, &str)>::new(),
            "hset_many requires at least one field",
        );
        assert!(matches!(err, Err(RedisError::Invalid(_))));
    }
}
