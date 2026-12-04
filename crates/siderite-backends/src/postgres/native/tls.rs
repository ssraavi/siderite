//! TLS for native PostgreSQL: the URL's `sslmode` and `sslrootcert`, and a
//! rustls connector for tokio-postgres.
//!
//! `sslmode` follows libpq and the SQLx backend:
//!
//! | `sslmode` | Transport | Server certificate |
//! |---|---|---|
//! | `disable` | plain | — |
//! | `allow`, `prefer` (default) | TLS when the server offers it | not checked |
//! | `require` | TLS | not checked |
//! | `verify-ca` | TLS | chain checked against the roots |
//! | `verify-full` | TLS | chain and host name checked |
//!
//! The roots are `sslrootcert` (a PEM file) when given, otherwise the
//! Mozilla roots bundled by `webpki-roots`. Channel binding is not offered.

use crate::url_query::query_pairs;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use siderite_orm::BackendError;
use std::future::Future;
use std::io;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::Socket;
use tokio_postgres::config::SslMode;
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect};
use tokio_rustls::TlsConnector;

/// How much of the server certificate is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verify {
    Nothing,
    Chain,
    Full,
}

/// The URL without the TLS keys tokio-postgres does not know, plus the
/// transport they ask for.
#[derive(Debug)]
pub(super) struct Split {
    /// The URL for `tokio_postgres::Config`.
    pub(super) url: String,
    /// The transport mode for `tokio_postgres::Config::ssl_mode`.
    pub(super) mode: SslMode,
    /// The connector, or `None` when TLS is disabled.
    pub(super) connector: Option<Connector>,
}

/// Take `sslmode` and `sslrootcert` out of a `postgres://` URL.
///
/// Args:
///     url: Database URL.
///
/// Returns:
///     The remaining URL and the TLS settings.
///
/// # Errors
/// [`BackendError::Connection`] for an unknown `sslmode` or an unreadable
/// root file; neither message repeats the URL.
#[cfg(test)]
pub(super) fn split(url: &str) -> Result<Split, BackendError> {
    split_with(url, &|_| None)
}

/// Take `sslmode` and `sslrootcert` out of `url`, falling back to
/// `PGSSLMODE` and `PGSSLROOTCERT` when the URL omits them.
pub(super) fn split_with(
    url: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Split, BackendError> {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let (mut mode, mut root) = (None, None);
    let mut kept = Vec::new();
    for (pair, (key, value)) in query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .zip(query_pairs(query))
    {
        match key.as_str() {
            "sslmode" => mode = Some(value),
            "sslrootcert" => root = Some(value),
            _ => kept.push(pair),
        }
    }
    let env_val = |name| env(name).filter(|v: &String| !v.is_empty());
    let mode = mode
        .or_else(|| env_val("PGSSLMODE"))
        .unwrap_or_else(|| String::from("prefer"));
    let root = root.or_else(|| env_val("PGSSLROOTCERT"));
    let (ssl_mode, verify) = match mode.as_str() {
        "disable" => (SslMode::Disable, Verify::Nothing),
        "allow" | "prefer" => (SslMode::Prefer, Verify::Nothing),
        "require" => (SslMode::Require, Verify::Nothing),
        "verify-ca" => (SslMode::Require, Verify::Chain),
        "verify-full" => (SslMode::Require, Verify::Full),
        other => {
            return Err(BackendError::Connection(format!(
                "unknown sslmode `{other}`"
            )));
        }
    };
    let connector = match ssl_mode {
        SslMode::Disable => None,
        _ => Some(Connector::new(verify, root.as_deref())?),
    };
    let mut url = base.to_owned();
    if !kept.is_empty() {
        url.push('?');
        url.push_str(&kept.join("&"));
    }
    Ok(Split {
        url,
        mode: ssl_mode,
        connector,
    })
}

/// Makes rustls connections for tokio-postgres.
#[derive(Clone)]
pub(super) struct Connector {
    config: Arc<ClientConfig>,
    verify: Verify,
}

impl std::fmt::Debug for Connector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connector").finish_non_exhaustive()
    }
}

impl Connector {
    pub(super) fn checks_hostname(&self) -> bool {
        self.verify == Verify::Full
    }

    fn new(verify: Verify, root: Option<&str>) -> Result<Self, BackendError> {
        // rustls 0.23.48+ deprecates `ring::default_provider()` for lacking post-quantum KX,
        // while `ring` remains intentional here so cross/musl builds need no C toolchain.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let refused = |e: rustls::Error| BackendError::Connection(e.to_string());
        let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(refused)?;
        let config = if verify == Verify::Nothing {
            let verifier = AcceptAny(provider.signature_verification_algorithms);
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        } else {
            let roots = Arc::new(roots(root)?);
            let webpki = WebPkiServerVerifier::builder_with_provider(roots, provider)
                .build()
                .map_err(|e| BackendError::Connection(e.to_string()))?;
            let verifier = Checked {
                inner: webpki,
                host: verify == Verify::Full,
            };
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth()
        };
        Ok(Self {
            config: Arc::new(config),
            verify,
        })
    }
}

/// The roots certificates are checked against.
fn roots(root: Option<&str>) -> Result<RootCertStore, BackendError> {
    let mut store = RootCertStore::empty();
    let Some(path) = root else {
        store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        return Ok(store);
    };
    let unreadable =
        |reason: String| BackendError::Connection(format!("cannot read sslrootcert: {reason}"));
    for cert in CertificateDer::pem_file_iter(path).map_err(|e| unreadable(e.to_string()))? {
        let cert = cert.map_err(|e| unreadable(e.to_string()))?;
        store.add(cert).map_err(|e| unreadable(e.to_string()))?;
    }
    if store.is_empty() {
        return Err(unreadable("no certificates in the file".into()));
    }
    Ok(store)
}

impl MakeTlsConnect<Socket> for Connector {
    type Stream = TlsStream;
    type TlsConnect = Connect;
    type Error = io::Error;

    fn make_tls_connect(&mut self, domain: &str) -> io::Result<Connect> {
        let name = if domain.is_empty() {
            if self.verify == Verify::Full {
                let msg = "sslmode=verify-full requires a host name";
                return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
            }
            // Empty domain is passed for Unix sockets and bare `hostaddr`.
            ServerName::IpAddress(Ipv4Addr::UNSPECIFIED.into())
        } else {
            ServerName::try_from(domain.to_owned())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?
        };
        Ok(Connect {
            config: Arc::clone(&self.config),
            name,
        })
    }
}

/// One pending TLS handshake.
pub(super) struct Connect {
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
}

type Handshake = Pin<Box<dyn Future<Output = io::Result<TlsStream>> + Send>>;

impl TlsConnect<Socket> for Connect {
    type Stream = TlsStream;
    type Error = io::Error;
    type Future = Handshake;

    fn connect(self, stream: Socket) -> Handshake {
        Box::pin(async move {
            let connector = TlsConnector::from(self.config);
            let stream = connector.connect(self.name, stream).await?;
            Ok(TlsStream(Box::new(stream)))
        })
    }
}

/// An established TLS connection.
pub(super) struct TlsStream(Box<tokio_rustls::client::TlsStream<Socket>>);

impl AsyncRead for TlsStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for TlsStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0).poll_shutdown(cx)
    }
}

impl tokio_postgres::tls::TlsStream for TlsStream {
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}

/// Checks the chain, and the host name when `host` is set.
#[derive(Debug)]
struct Checked {
    inner: Arc<WebPkiServerVerifier>,
    host: bool,
}

impl ServerCertVerifier for Checked {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let checked =
            self.inner
                .verify_server_cert(end_entity, intermediates, server_name, ocsp, now);
        match checked {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) if !self.host => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Accepts any certificate (`prefer`, `require`), still checking that the
/// handshake is signed by the certificate presented.
#[derive(Debug)]
struct AcceptAny(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_keys_leave_the_url() -> Result<(), BackendError> {
        let split = split(
            "postgres://u:p@h/db?application_name=a&sslmode=verify-full\
             &sslrootcert=%2Ftmp%2Fmissing.pem",
        );
        let Err(BackendError::Connection(message)) = split else {
            panic!("a missing root file must fail");
        };
        assert!(message.starts_with("cannot read sslrootcert"), "{message}");
        let plain = super::split("postgres://u:p@h/db?sslmode=disable")?;
        assert_eq!(plain.url, "postgres://u:p@h/db");
        assert!(plain.connector.is_none());
        let kept = super::split("postgres://h/db?connect_timeout=5")?;
        assert_eq!(kept.url, "postgres://h/db?connect_timeout=5");
        assert!(matches!(kept.mode, SslMode::Prefer));
        Ok(())
    }

    #[test]
    fn unknown_modes_are_refused() {
        let refused = super::split("postgres://h/db?sslmode=bogus").err();
        assert!(matches!(refused, Some(BackendError::Connection(_))));
    }

    #[test]
    fn empty_domain_allowed_unless_verify_full() -> Result<(), BackendError> {
        let missing = || BackendError::Connection("missing connector".into());
        let mut req = super::split("postgres://h/db?sslmode=require")?
            .connector
            .ok_or_else(missing)?;
        assert!(req.make_tls_connect("").is_ok());

        let mut ca = super::split("postgres://h/db?sslmode=verify-ca")?
            .connector
            .ok_or_else(missing)?;
        assert!(ca.make_tls_connect("").is_ok());

        let mut full = super::split("postgres://h/db?sslmode=verify-full")?
            .connector
            .ok_or_else(missing)?;
        assert!(full.make_tls_connect("").is_err());
        Ok(())
    }
}
