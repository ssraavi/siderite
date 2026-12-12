//! Connection poolers in front of PostgreSQL: the URL keys that describe
//! them, and what changes in transaction mode.
//!
//! A transaction-mode pooler (PgBouncer `pool_mode = transaction`,
//! Supabase's Supavisor on port 6543) hands each transaction, or each
//! statement outside one, to whichever server connection is free. So
//! nothing may outlive a transaction: no named prepared statements, no
//! session `SET`, no session advisory lock.
//!
//! Siderite keys, taken out of the URL before the driver reads it:
//!
//! | Key | Values | Effect |
//! |---|---|---|
//! | `pooler` | `session`, `transaction` | the [`PoolerMode`] |
//! | `pgbouncer` | `true` | same as `pooler=transaction` |
//! | `statement_cache` | count | [`statement_cache`] (session mode) |
//! | `session_port` | port | session endpoint for migration locks |
//!
//! Without `pooler`, a `*.pooler.supabase.com` host on port 6543 is in
//! transaction mode, with its session endpoint on port 5432.
//!
//! [`statement_cache`]: super::NativePgOptions::statement_cache

use crate::url_query::query_pairs;
use siderite_orm::BackendError;
use tokio_postgres::Config;
use tokio_postgres::config::Host;

/// Supabase's shared pooler (Supavisor) host suffix.
const SUPABASE_POOLER: &str = ".pooler.supabase.com";
/// Supavisor's transaction-mode port.
const SUPABASE_TRANSACTION_PORT: u16 = 6543;
/// Supavisor's session-mode port.
const SUPABASE_SESSION_PORT: u16 = 5432;

/// How the server behind the URL keeps session state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PoolerMode {
    /// Decide from the URL: `pooler`/`pgbouncer` keys, then the
    /// Supabase pooler host and port; otherwise [`Session`](Self::Session).
    #[default]
    Auto,
    /// Each pooled connection is one server session: a direct
    /// connection or a session-mode pooler. Statements are prepared
    /// and cached.
    Session,
    /// A transaction-mode pooler: unnamed statements only, and session
    /// settings applied per transaction.
    Transaction,
}

/// The Siderite keys found in a URL.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct UrlKeys {
    /// `pooler` or `pgbouncer`.
    pub(super) pooler: Option<PoolerMode>,
    /// `statement_cache`.
    pub(super) statement_cache: Option<usize>,
    /// `session_port`.
    pub(super) session_port: Option<u16>,
}

/// Take the Siderite keys out of a `postgres://` URL.
///
/// Args:
///     url: Database URL; a key/value connection string is returned
///         unchanged.
///
/// Returns:
///     The URL for the driver and the keys it held.
///
/// # Errors
/// [`BackendError::Connection`] for a bad value; the message names the
/// key, never the URL.
pub(super) fn split(url: &str) -> Result<(String, UrlKeys), BackendError> {
    let mut keys = UrlKeys::default();
    let Some((base, query)) = url.split_once('?') else {
        return Ok((url.to_owned(), keys));
    };
    let mut kept = Vec::new();
    let raw = query.split('&').filter(|pair| !pair.is_empty());
    for (pair, (key, value)) in raw.zip(query_pairs(Some(query))) {
        match key.as_str() {
            "pooler" => keys.pooler = Some(mode(&value)?),
            "pgbouncer" => keys.pooler = pgbouncer(&value)?,
            "statement_cache" => {
                keys.statement_cache = Some(number(&key, &value)?);
            }
            "session_port" => {
                keys.session_port = Some(number(&key, &value)?);
            }
            _ => kept.push(pair),
        }
    }
    let mut out = base.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    Ok((out, keys))
}

fn mode(value: &str) -> Result<PoolerMode, BackendError> {
    match value {
        "session" => Ok(PoolerMode::Session),
        "transaction" => Ok(PoolerMode::Transaction),
        other => Err(BackendError::Connection(format!(
            "unknown pooler `{other}` (expected session or transaction)"
        ))),
    }
}

fn pgbouncer(value: &str) -> Result<Option<PoolerMode>, BackendError> {
    match value {
        "true" | "1" => Ok(Some(PoolerMode::Transaction)),
        "false" | "0" => Ok(None),
        other => Err(BackendError::Connection(format!(
            "invalid pgbouncer `{other}` (expected true or false)"
        ))),
    }
}

fn number<T>(key: &str, value: &str) -> Result<T, BackendError>
where
    T: std::str::FromStr,
{
    let bad = format!("invalid {key} `{value}`");
    value.parse().map_err(|_| BackendError::Connection(bad))
}

/// [`settle`]'s answer.
type Out = Pooling;

/// The pooler mode and session port in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pooling {
    /// Never [`PoolerMode::Auto`].
    pub(super) mode: PoolerMode,
    /// Port of a session endpoint on the same hosts, if known.
    pub(super) session_port: Option<u16>,
}

/// Settle the pooler mode.
///
/// Args:
///     keys: What the URL said.
///     option: [`NativePgOptions::pooler`](super::NativePgOptions::pooler).
///     configs: Resolved endpoints.
///
/// Returns:
///     The mode (URL key, then option, then detection) and session port.
pub(super) fn settle(keys: &UrlKeys, opt: PoolerMode, cfgs: &[Config]) -> Out {
    let supabase = cfgs.iter().any(supabase_transaction);
    let chosen = keys.pooler.unwrap_or(opt);
    let mode = match chosen {
        PoolerMode::Auto if supabase => PoolerMode::Transaction,
        PoolerMode::Auto => PoolerMode::Session,
        other => other,
    };
    let session_port = keys
        .session_port
        .or_else(|| supabase.then_some(SUPABASE_SESSION_PORT));
    Pooling { mode, session_port }
}

/// Whether `host` is Supabase's shared pooler.
fn is_supabase(host: &str) -> bool {
    host.to_ascii_lowercase().ends_with(SUPABASE_POOLER)
}

/// Whether `config` is Supavisor's transaction endpoint.
fn supabase_transaction(config: &Config) -> bool {
    let on_port = config.get_ports().contains(&SUPABASE_TRANSACTION_PORT);
    let supabase = |host: &Host| match host {
        Host::Tcp(name) => is_supabase(name),
        #[cfg(unix)]
        Host::Unix(_) => false,
    };
    on_port && config.get_hosts().iter().any(supabase)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::str::FromStr;

    fn config(url: &str) -> Config {
        Config::from_str(url).unwrap()
    }

    #[test]
    fn siderite_keys_leave_the_url() {
        let (url, keys) = split(
            "postgres://u:p@h:6543/db?sslmode=require&pgbouncer=true\
             &statement_cache=5&session_port=5432&application_name=a",
        )
        .unwrap();
        assert_eq!(
            url,
            "postgres://u:p@h:6543/db?sslmode=require&application_name=a"
        );
        assert_eq!(
            keys,
            UrlKeys {
                pooler: Some(PoolerMode::Transaction),
                statement_cache: Some(5),
                session_port: Some(5432),
            }
        );
    }

    #[test]
    fn plain_urls_pass_through() {
        let (url, keys) = split("postgres://h/db").unwrap();
        assert_eq!(url, "postgres://h/db");
        assert_eq!(keys, UrlKeys::default());
        let (url, keys) = split("postgres://h/db?pooler=session").unwrap();
        assert_eq!(url, "postgres://h/db");
        assert_eq!(keys.pooler, Some(PoolerMode::Session));
    }

    #[test]
    fn bad_values_name_the_key_only() {
        for url in [
            "postgres://u:secret@h/db?pooler=statement",
            "postgres://u:secret@h/db?pgbouncer=yes",
            "postgres://u:secret@h/db?statement_cache=-1",
            "postgres://u:secret@h/db?session_port=99999",
        ] {
            let text = split(url).unwrap_err().to_string();
            assert!(!text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn supabase_transaction_pooler_is_detected() {
        let host = "aws-0-eu-west-1.pooler.supabase.com";
        let tx = [config(&format!("postgres://u@{host}:6543/postgres"))];
        let pooling = settle(&UrlKeys::default(), PoolerMode::Auto, &tx);
        assert_eq!(pooling.mode, PoolerMode::Transaction);
        assert_eq!(pooling.session_port, Some(5432));
        let session = [config(&format!("postgres://u@{host}:5432/postgres"))];
        let pooling = settle(&UrlKeys::default(), PoolerMode::Auto, &session);
        assert_eq!(pooling.mode, PoolerMode::Session);
        assert_eq!(pooling.session_port, None);
    }

    #[test]
    fn url_key_beats_option_beats_detection() {
        let host = "x.pooler.supabase.com";
        let tx = [config(&format!("postgres://u@{host}:6543/db"))];
        let keys = UrlKeys {
            pooler: Some(PoolerMode::Session),
            ..UrlKeys::default()
        };
        assert_eq!(
            settle(&keys, PoolerMode::Transaction, &tx).mode,
            PoolerMode::Session
        );
        let direct = [config("postgres://u@db.x.supabase.co:5432/db")];
        let keys = UrlKeys::default();
        assert_eq!(
            settle(&keys, PoolerMode::Transaction, &direct).mode,
            PoolerMode::Transaction
        );
        assert_eq!(
            settle(&keys, PoolerMode::Auto, &direct).mode,
            PoolerMode::Session
        );
    }
}
