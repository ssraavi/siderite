//! libpq `PG*` environment variables and `.pgpass` fallback for
//! native PostgreSQL connections.
//!
//! Settings in the connection URL always win over `PG*` variables, and
//! `PGPASSWORD` wins over `.pgpass`. Supported variables:
//! `PGHOST`, `PGHOSTADDR`, `PGPORT`, `PGUSER`, `PGPASSWORD`,
//! `PGPASSFILE`, `PGDATABASE`, `PGAPPNAME`, `PGCONNECT_TIMEOUT`,
//! `PGSSLMODE`, `PGSSLROOTCERT`, and `PGTARGETSESSIONATTRS`.

use super::tls::{self, Connector};
use crate::url_query::query_pairs;
use siderite_orm::BackendError;
use std::io::Read as _;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;
use tokio_postgres::Config;
use tokio_postgres::config::{Host, TargetSessionAttrs};

/// Endpoint configurations and TLS connector after resolving URL, `PG*`
/// variables and `.pgpass`.
pub(super) struct Resolved {
    pub(super) configs: Vec<Config>,
    pub(super) connector: Option<Connector>,
}

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Resolve `url` with process environment variables and `.pgpass`.
pub(super) fn resolve(url: &str) -> Result<Resolved, BackendError> {
    resolve_with(url, &|name| std::env::var(name).ok())
}

fn resolve_with(url: &str, env: Env<'_>) -> Result<Resolved, BackendError> {
    let has_tsa = url_sets_key(url, "target_session_attrs");
    let split = tls::split_with(url, env)?;
    let parse_err = |e: tokio_postgres::Error| {
        // Hide URL credentials; keep only driver diagnostics.
        BackendError::Connection(e.to_string())
    };
    let explicit_ports = explicit_url_ports(&split.url)?;
    let mut base = Config::from_str(&split.url).map_err(parse_err)?;
    base.ssl_mode(split.mode);
    apply_env(&mut base, has_tsa, env)?;
    let env_ports = if needs_env_port(&explicit_ports) {
        parse_env_ports(env)?
    } else {
        Vec::new()
    };
    let ip_tls_host = split
        .connector
        .as_ref()
        .is_some_and(|c| !c.checks_hostname());
    let configs = expand_endpoints(
        &base,
        &explicit_ports,
        &env_ports,
        ip_tls_host,
        // Lookup env for `.pgpass`.
        env,
    )?;
    Ok(Resolved {
        configs,
        connector: split.connector,
    })
}

fn non_empty(env: Env<'_>, name: &str) -> Option<String> {
    env(name).filter(|value| !value.is_empty())
}

fn needs_env_port(explicit_ports: &[Option<u16>]) -> bool {
    explicit_ports.is_empty() || explicit_ports.iter().any(Option::is_none)
}

fn parse_env_ports(env: Env<'_>) -> Result<Vec<u16>, BackendError> {
    let mut ports = Vec::new();
    if let Some(raw_list) = non_empty(env, "PGPORT") {
        for raw in split_csv(&raw_list) {
            let bad = |_| {
                let msg = format!("invalid PGPORT `{raw}`");
                BackendError::Connection(msg)
            };
            ports.push(raw.parse::<u16>().map_err(bad)?);
        }
    }
    Ok(ports)
}

fn strip_pg_scheme(url: &str) -> Option<&str> {
    let lower = url.get(..13).map(str::to_ascii_lowercase);
    if lower.as_deref() == Some("postgresql://") {
        return url.get(13..);
    }
    let lower = url.get(..11).map(str::to_ascii_lowercase);
    if lower.as_deref() == Some("postgres://") {
        return url.get(11..);
    }
    None
}

fn explicit_url_ports(url: &str) -> Result<Vec<Option<u16>>, BackendError> {
    if let Some(rest) = strip_pg_scheme(url) {
        let authority = rest.split(['/', '?']).next().unwrap_or("");
        let hosts_part = authority
            .rsplit_once('@')
            // Authority without userinfo.
            .map_or(authority, |(_, h)| h);
        let mut slots = if hosts_part.is_empty() {
            Vec::new()
        } else {
            let mut parsed = Vec::new();
            for chunk in hosts_part.split(',') {
                parsed.push(chunk_explicit_port(chunk));
            }
            parsed
        };
        if let Some((_, query)) = url.split_once('?') {
            for (k, v) in query_pairs(Some(query)) {
                if k == "port" && !v.is_empty() {
                    slots = parse_explicit_csv(&v)?;
                }
            }
        }
        return Ok(slots);
    }
    for part in split_kv_tokens(url) {
        if let Some((k, raw_v)) = part.split_once('=')
            && k == "port"
        {
            let v = raw_v
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .unwrap_or(raw_v);
            if !v.is_empty() {
                return parse_explicit_csv(v);
            }
        }
    }
    Ok(Vec::new())
}

fn chunk_explicit_port(chunk: &str) -> Option<u16> {
    let raw = if chunk.starts_with('[') {
        let idx = chunk.find(']')?;
        chunk[idx + 1..].strip_prefix(':')?
    } else {
        chunk.split_once(':')?.1
    };
    let bytes = crate::url_query::percent_decode(raw, false);
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded.is_empty() {
        None
    } else {
        decoded.parse::<u16>().ok()
    }
}

fn parse_explicit_csv(raw: &str) -> Result<Vec<Option<u16>>, BackendError> {
    let mut out = Vec::new();
    for item in split_csv(raw) {
        let port = item
            .parse::<u16>()
            .map_err(|_| BackendError::Connection("invalid port".into()))?;
        out.push(Some(port));
    }
    Ok(out)
}

fn split_kv_tokens(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut in_quote = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' && in_quote {
                i += 2;
                continue;
            }
            if bytes[i] == b'\'' {
                in_quote = !in_quote;
            } else if bytes[i].is_ascii_whitespace() && !in_quote {
                break;
            }
            i += 1;
        }
        out.push(&raw[start..i]);
    }
    out
}

fn apply_env(
    config: &mut Config,
    has_tsa: bool,
    // Environment lookup.
    env: Env<'_>,
) -> Result<(), BackendError> {
    if config.get_hostaddrs().is_empty() {
        apply_hostaddrs(config, env)?;
    }
    if config.get_hosts().is_empty() {
        apply_hosts(config, env)?;
    }
    if config.get_hosts().is_empty() && config.get_hostaddrs().is_empty() {
        config.host("localhost");
    }
    if config.get_user().is_none()
        && let Some(user) = non_empty(env, "PGUSER").or_else(|| os_user(env))
    {
        config.user(user);
    }
    if config.get_dbname().is_none()
        && let Some(db) = non_empty(env, "PGDATABASE")
    {
        config.dbname(db);
    }
    if config.get_application_name().is_none()
        && let Some(app) = non_empty(env, "PGAPPNAME")
    {
        config.application_name(app);
    }
    if config.get_connect_timeout().is_none()
        && let Some(raw) = non_empty(env, "PGCONNECT_TIMEOUT")
    {
        let bad = |_| {
            let msg = format!("invalid PGCONNECT_TIMEOUT `{raw}`");
            BackendError::Connection(msg)
        };
        let secs = raw.parse::<u64>().map_err(bad)?;
        config.connect_timeout(Duration::from_secs(secs));
    }
    if !has_tsa && let Some(raw) = non_empty(env, "PGTARGETSESSIONATTRS") {
        config.target_session_attrs(parse_tsa(&raw)?);
    }
    if config.get_password().is_none()
        && let Some(pw) = non_empty(env, "PGPASSWORD")
    {
        config.password(pw);
    }
    Ok(())
}

fn apply_hostaddrs(
    config: &mut Config,
    // Environment lookup for `PGHOSTADDR`.
    env: Env<'_>,
) -> Result<(), BackendError> {
    if let Some(addrs) = non_empty(env, "PGHOSTADDR") {
        for raw in split_csv(&addrs) {
            let bad = |_| {
                let msg = format!("invalid PGHOSTADDR `{raw}`");
                BackendError::Connection(msg)
            };
            let ip = raw.parse::<IpAddr>().map_err(bad)?;
            config.hostaddr(ip);
        }
    }
    Ok(())
}

fn apply_hosts(config: &mut Config, env: Env<'_>) -> Result<(), BackendError> {
    if let Some(hosts) = non_empty(env, "PGHOST") {
        for host in split_csv(&hosts) {
            add_host(config, host);
        }
    }
    Ok(())
}

fn add_host(config: &mut Config, host: &str) {
    #[cfg(unix)]
    if host.starts_with('/') {
        config.host_path(host);
        return;
    }
    config.host(host);
}

fn split_csv(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(',').map(str::trim).filter(|s| !s.is_empty())
}

fn os_user(env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    #[cfg(windows)]
    return non_empty(env, "USERNAME");
    #[cfg(not(windows))]
    non_empty(env, "USER")
}

fn parse_tsa(raw: &str) -> Result<TargetSessionAttrs, BackendError> {
    match raw {
        "any" => Ok(TargetSessionAttrs::Any),
        "read-write" => Ok(TargetSessionAttrs::ReadWrite),
        "read-only" => Ok(TargetSessionAttrs::ReadOnly),
        other => Err(BackendError::Connection(format!(
            "unknown PGTARGETSESSIONATTRS `{other}`"
        ))),
    }
}

fn url_sets_key(url: &str, key: &str) -> bool {
    if let Some((_, query)) = url.split_once('?') {
        return query_pairs(Some(query)).any(|(k, _)| k == key);
    }
    url.split_whitespace()
        .any(|part| part.split_once('=').is_some_and(|(k, _)| k == key))
}

fn expand_endpoints(
    base: &Config,
    explicit_ports: &[Option<u16>],
    env_ports: &[u16],
    ip_tls_host: bool,
    // Environment lookup for `.pgpass`.
    env: Env<'_>,
) -> Result<Vec<Config>, BackendError> {
    let hosts = base.get_hosts();
    let addrs = base.get_hostaddrs();
    if !hosts.is_empty() && !addrs.is_empty() && hosts.len() != addrs.len() {
        return Err(BackendError::Connection(
            "host count does not match hostaddr count".into(),
        ));
    }
    let count = hosts.len().max(addrs.len());
    if explicit_ports.len() > 1 && explicit_ports.len() != count {
        return Err(BackendError::Connection(
            "port count does not match host count".into(),
        ));
    }
    if env_ports.len() > 1 && env_ports.len() != count && needs_env_port(explicit_ports) {
        return Err(BackendError::Connection(
            "port count does not match host count".into(),
        ));
    }
    let pgpass = base
        .get_password()
        .is_none()
        .then(|| pgpass_path(env).and_then(|p| read_pgpass_checked(&p)))
        .flatten();
    let mut configs = Vec::with_capacity(count);
    for idx in 0..count {
        let mut cfg = copy_base_config(base);
        let host = hosts.get(idx);
        let addr = addrs.get(idx).copied();
        let uri_port = if explicit_ports.len() == 1 {
            explicit_ports[0]
        } else {
            explicit_ports.get(idx).copied().flatten()
        };
        let env_port = if env_ports.len() == 1 {
            Some(env_ports[0])
        } else {
            env_ports.get(idx).copied()
        };
        let port = uri_port.or(env_port);
        if let Some(h) = host {
            match h {
                Host::Tcp(name) => {
                    cfg.host(name);
                }
                #[cfg(unix)]
                Host::Unix(path) => {
                    cfg.host_path(path);
                }
                #[cfg(not(unix))]
                _ => {}
            }
        }
        if let Some(ip) = addr {
            cfg.hostaddr(ip);
            // Provide a TLS host identity when hostname checks are off.
            if host.is_none() && ip_tls_host {
                cfg.host(ip.to_string());
            }
        }
        if let Some(p) = port {
            cfg.port(p);
        }
        if cfg.get_password().is_none()
            && let Some(contents) = pgpass.as_deref()
        {
            let def_port = port.unwrap_or(5432);
            let matched = lookup_pgpass(contents, &cfg, host, addr, def_port);
            if let Some(pw) = matched {
                cfg.password(pw);
            }
        }
        configs.push(cfg);
    }
    Ok(configs)
}

/// `config` with its port replaced by `port`, hosts kept.
///
/// Args:
///     config: One resolved endpoint.
///     port: The new port.
///
/// Returns:
///     The endpoint on `port`.
pub(super) fn with_port(config: &Config, port: u16) -> Config {
    let mut cfg = copy_base_config(config);
    for host in config.get_hosts() {
        match host {
            Host::Tcp(name) => {
                cfg.host(name);
            }
            #[cfg(unix)]
            Host::Unix(path) => {
                cfg.host_path(path);
            }
        }
    }
    for addr in config.get_hostaddrs() {
        cfg.hostaddr(*addr);
    }
    cfg.port(port);
    cfg
}

fn copy_base_config(base: &Config) -> Config {
    let mut cfg = Config::new();
    if let Some(u) = base.get_user() {
        cfg.user(u);
    }
    if let Some(pw) = base.get_password() {
        cfg.password(pw);
    }
    if let Some(db) = base.get_dbname() {
        cfg.dbname(db);
    }
    if let Some(opts) = base.get_options() {
        cfg.options(opts);
    }
    if let Some(app) = base.get_application_name() {
        cfg.application_name(app);
    }
    cfg.ssl_mode(base.get_ssl_mode());
    cfg.ssl_negotiation(base.get_ssl_negotiation());
    if let Some(t) = base.get_connect_timeout() {
        cfg.connect_timeout(*t);
    }
    if let Some(t) = base.get_tcp_user_timeout() {
        cfg.tcp_user_timeout(*t);
    }
    cfg.keepalives(base.get_keepalives());
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg.keepalives_idle(base.get_keepalives_idle());
        if let Some(iv) = base.get_keepalives_interval() {
            cfg.keepalives_interval(iv);
        }
        if let Some(r) = base.get_keepalives_retries() {
            cfg.keepalives_retries(r);
        }
    }
    cfg.target_session_attrs(base.get_target_session_attrs());
    cfg.channel_binding(base.get_channel_binding());
    cfg.load_balance_hosts(base.get_load_balance_hosts());
    cfg
}

fn pgpass_path(env: Env<'_>) -> Option<PathBuf> {
    if let Some(path) = non_empty(env, "PGPASSFILE") {
        return Some(PathBuf::from(path));
    }
    #[cfg(windows)]
    return non_empty(env, "APPDATA")
        .map(|base| Path::new(&base).join("postgresql").join("pgpass.conf"));
    #[cfg(not(windows))]
    non_empty(env, "HOME").map(|home| Path::new(&home).join(".pgpass"))
}

fn open_pgpass_nonblocking(path: &Path) -> Option<std::fs::File> {
    #[cfg(unix)]
    {
        use rustix::fs::{CWD, Mode, OFlags, openat};
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        openat(CWD, path, flags, Mode::empty())
            .ok()
            .map(std::fs::File::from)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::open(path).ok()
    }
}

fn read_pgpass_checked(path: &Path) -> Option<String> {
    let mut file = open_pgpass_nonblocking(path)?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            tracing::warn!(
                path = %path.display(),
                "ignoring password file: group or world permissions set"
            );
            return None;
        }
    }
    let mut contents = String::new();
    file.read_to_string(&mut contents).ok()?;
    Some(contents)
}

fn lookup_pgpass(
    contents: &str,
    config: &Config,
    host: Option<&Host>,
    addr: Option<IpAddr>,
    port: u16,
) -> Option<String> {
    let user = config.get_user().unwrap_or("");
    let dbname = config
        .get_dbname()
        .or_else(|| config.get_user())
        .unwrap_or("");
    let target_host = pgpass_target_host(host, addr)?;
    let port_str = port.to_string();
    for raw_line in contents.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some([h, p, db, u, pw]) = parse_pgpass_line(line) else {
            continue;
        };
        if field_matches(&h, &target_host)
            && field_matches(&p, &port_str)
            && field_matches(&db, dbname)
            && field_matches(&u, user)
        {
            return Some(pw.value);
        }
    }
    None
}

fn pgpass_target_host(
    host: Option<&Host>,
    // Resolved IP fallback when `host` is absent.
    addr: Option<IpAddr>,
) -> Option<String> {
    if let Some(h) = host {
        return match h {
            Host::Tcp(name) => Some(name.clone()),
            #[cfg(unix)]
            Host::Unix(path) => Some(path.to_string_lossy().into_owned()),
            #[cfg(not(unix))]
            _ => None,
        };
    }
    addr.map(|ip| ip.to_string())
}

struct Field {
    value: String,
    wildcard: bool,
}

fn field_matches(pattern: &Field, target: &str) -> bool {
    pattern.wildcard || pattern.value == target
}

fn parse_pgpass_line(line: &str) -> Option<[Field; 5]> {
    let mut fields = Vec::with_capacity(5);
    let mut current = String::new();
    let mut escaped_star = false;
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some(next) => {
                    if next == '*' {
                        escaped_star = true;
                    }
                    current.push(next);
                }
                None => current.push('\\'),
            },
            ':' => {
                if fields.len() == 4 {
                    return None;
                }
                let wildcard = current == "*" && !escaped_star;
                fields.push(Field {
                    value: std::mem::take(&mut current),
                    wildcard,
                });
                escaped_star = false;
            }
            other => current.push(other),
        }
    }
    if fields.len() != 4 {
        return None;
    }
    fields.push(Field {
        value: current,
        wildcard: false,
    });
    fields.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio_postgres::config::SslMode;

    type Map = Box<dyn Fn(&str) -> Option<String>>;

    fn env_map(pairs: &[(&str, &str)]) -> Map {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Box::new(move |key| map.get(key).cloned())
    }

    #[test]
    fn pg_env_overrides_and_defaults() -> Result<(), BackendError> {
        let env = env_map(&[
            ("PGHOST", "env-host"),
            ("PGPORT", "6432"),
            ("PGUSER", "env_user"),
            ("PGPASSWORD", "env_pw"),
            ("PGDATABASE", "env_db"),
            ("PGAPPNAME", "env_app"),
            ("PGCONNECT_TIMEOUT", "12"),
            ("PGSSLMODE", "require"),
            ("PGTARGETSESSIONATTRS", "read-write"),
        ]);
        let resolved = resolve_with("postgres://", &*env)?;
        let c = &resolved.configs[0];
        assert_eq!(c.get_hosts(), &[Host::Tcp("env-host".into())]);
        assert_eq!(c.get_ports(), &[6432]);
        assert_eq!(c.get_user(), Some("env_user"));
        assert_eq!(c.get_password(), Some(b"env_pw".as_slice()));
        assert_eq!(c.get_dbname(), Some("env_db"));
        assert_eq!(c.get_application_name(), Some("env_app"));
        assert_eq!(c.get_connect_timeout(), Some(&Duration::from_secs(12)));
        assert_eq!(c.get_ssl_mode(), SslMode::Require);
        let tsa = TargetSessionAttrs::ReadWrite;
        assert_eq!(c.get_target_session_attrs(), tsa);

        let url = "postgres://u1:p1@url-host:5555/u_db?sslmode=disable";
        let url_wins = resolve_with(url, &*env)?;
        let u = &url_wins.configs[0];
        assert_eq!(u.get_hosts(), &[Host::Tcp("url-host".into())]);
        assert_eq!(u.get_ports(), &[5555]);
        assert_eq!(u.get_user(), Some("u1"));
        assert_eq!(u.get_password(), Some(b"p1".as_slice()));
        assert_eq!(u.get_dbname(), Some("u_db"));
        assert_eq!(u.get_ssl_mode(), SslMode::Disable);

        let bare = resolve_with("postgres://", &|_| None)?;
        assert_eq!(
            bare.configs[0].get_hosts(),
            &[Host::Tcp("localhost".into())]
        );

        let ha_env = env_map(&[("PGHOSTADDR", "127.0.0.1")]);
        let combined = resolve_with("postgres://u1@url-host/u_db", &*ha_env)?;
        assert_eq!(
            combined.configs[0].get_hosts(),
            &[Host::Tcp("url-host".into())]
        );
        assert_eq!(
            combined.configs[0].get_hostaddrs(),
            &[IpAddr::from([127, 0, 0, 1])]
        );

        let port_env = env_map(&[("PGPORT", "6432")]);
        let omitted_u = "postgres://u1@host-only/db";
        let omitted_port = resolve_with(omitted_u, &*port_env)?;
        assert_eq!(omitted_port.configs[0].get_ports(), &[6432]);

        let mixed = resolve_with("postgres://u1@h1:5555,h2/db", &*port_env)?;
        assert_eq!(mixed.configs[0].get_ports(), &[5555]);
        assert_eq!(mixed.configs[1].get_ports(), &[6432]);

        let addr_req_u = "postgres:///db?sslmode=require";
        let addr_req = resolve_with(addr_req_u, &*ha_env)?;
        assert!(!addr_req.configs[0].get_hosts().is_empty());
        let addr_full_u = "postgres:///db?sslmode=verify-full";
        let addr_full = resolve_with(addr_full_u, &*ha_env)?;
        assert!(addr_full.configs[0].get_hosts().is_empty());

        let bad_pgport = env_map(&[("PGPORT", "not_a_port")]);
        let explicit_u = "postgres://u1@host:%35%35%35%35/db";
        let kept_port = resolve_with(explicit_u, &*bad_pgport)?;
        assert_eq!(kept_port.configs[0].get_ports(), &[5555]);
        Ok(())
    }

    #[test]
    fn pgpass_matches_and_checks_perms() -> Result<(), BackendError> {
        let tmp = std::env::temp_dir();
        let dir = tmp.join(format!("siderite-pgpass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = |e: std::io::Error| BackendError::Connection(e.to_string());
        std::fs::create_dir_all(&dir).map_err(err)?;
        let file = dir.join("pgpass");
        std::fs::write(
            &file,
            "# comment\n\n\
             other:5432:*:alice:wrong\n\
             db.local:5432:appdb:alice:pa\\:ss\\\\word\n\
             backup.local:5433:appdb:alice:backup_pw\n\
             db.local:6432:appdb:alice:env_port_pw\n\
             /tmp/pg-a:5432:appdb:alice:sock_a_pw\n\
             *:5432:*:*:fallback\n",
        )
        .map_err(err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&file, perms).map_err(err)?;
        }
        let path_str = file.to_string_lossy().into_owned();
        let env = env_map(&[("PGPASSFILE", &path_str)]);
        let alice_url = "postgres://alice@db.local/appdb";
        let res = resolve_with(alice_url, &*env)?;
        let expected_pw = Some(b"pa:ss\\word".as_slice());
        assert_eq!(res.configs[0].get_password(), expected_pw);

        let p_pairs = [("PGPASSFILE", path_str.as_str()), ("PGPORT", "6432")];
        let port_env = env_map(&p_pairs);
        let port_res = resolve_with(alice_url, &*port_env)?;
        assert_eq!(
            port_res.configs[0].get_password(),
            Some(b"env_port_pw".as_slice())
        );

        #[cfg(unix)]
        {
            let sock_a_u = "postgres://alice@/appdb?host=/tmp/pg-a";
            let sock_a = resolve_with(sock_a_u, &*env)?;
            assert_eq!(
                sock_a.configs[0].get_password(),
                Some(b"sock_a_pw".as_slice())
            );
            let sock_b_u = "postgres://alice@/appdb?host=/tmp/pg-b";
            let sock_b = resolve_with(sock_b_u, &*env)?;
            assert_eq!(
                sock_b.configs[0].get_password(),
                Some(b"fallback".as_slice())
            );

            let fifo = dir.join("fifo_pgpass");
            let made = std::process::Command::new("mkfifo")
                .args(["-m", "600"])
                .arg(&fifo)
                .status();
            if made.is_ok_and(|s| s.success()) {
                let fifo_str = fifo.to_string_lossy().into_owned();
                let fifo_env = env_map(&[("PGPASSFILE", &fifo_str)]);
                let res = resolve_with(alice_url, &*fifo_env)?;
                assert_eq!(res.configs[0].get_password(), None);
            }
        }

        let multi_url = "postgres://alice@db.local:5432,noentry:5433/appdb";
        let multi = resolve_with(multi_url, &*env)?;
        assert_eq!(multi.configs.len(), 2);
        assert_eq!(multi.configs[0].get_password(), expected_pw);
        assert_eq!(multi.configs[1].get_password(), None);

        let multi_match = resolve_with(
            "postgres://alice@db.local:5432,backup.local:5433/appdb",
            &*env,
        )?;
        assert_eq!(multi_match.configs[0].get_password(), expected_pw);
        assert_eq!(
            multi_match.configs[1].get_password(),
            Some(b"backup_pw".as_slice())
        );

        let cross_port = resolve_with(
            "postgres://alice@db.local:5433,backup.local:5432/appdb",
            &*env,
        )?;
        assert_eq!(cross_port.configs[0].get_password(), None);
        assert_eq!(
            cross_port.configs[1].get_password(),
            Some(b"fallback".as_slice())
        );

        let bob_url = "postgres://bob@anyhost/otherdb";
        let wild = resolve_with(bob_url, &*env)?;
        let fallback_pw = Some(b"fallback".as_slice());
        assert_eq!(wild.configs[0].get_password(), fallback_pw);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let open_perms = std::fs::Permissions::from_mode(0o644);
            std::fs::set_permissions(&file, open_perms).map_err(err)?;
            let rejected = resolve_with(alice_url, &*env)?;
            assert_eq!(rejected.configs[0].get_password(), None);
        }
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
