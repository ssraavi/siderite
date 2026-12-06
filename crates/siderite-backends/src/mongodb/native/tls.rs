//! Verified TLS for the native connection pool.
//!
//! The workspace enables MongoDB's Rustls integration, whose
//! `TlsOptions` has no programmatic hostname verification override.

use mongodb::options::TlsOptions;
use rustls::pki_types::pem::{Error as PemError, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore};
use std::path::Path;
use std::sync::Arc;
use tokio_rustls::TlsConnector;

pub(super) fn connector(options: &TlsOptions) -> Result<TlsConnector, String> {
    if options.allow_invalid_certificates == Some(true) {
        let message = "the native pool requires verified TLS certificates";
        return Err(message.into());
    }
    let roots = if let Some(path) = &options.ca_file_path {
        let mut roots = RootCertStore::empty();
        for certificate in certificates(path)? {
            roots.add(certificate).map_err(|error| error.to_string())?;
        }
        roots
    } else {
        let defaults = webpki_roots::TLS_SERVER_ROOTS.iter().cloned();
        RootCertStore::from_iter(defaults)
    };
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .with_root_certificates(roots);
    let config = match &options.cert_key_file_path {
        Some(path) => {
            let chain = certificates(path)?;
            let key = PrivateKeyDer::from_pem_file(path);
            let key = key.map_err(|error| error.to_string())?;
            config
                .with_client_auth_cert(chain, key)
                .map_err(|error| error.to_string())?
        }
        None => config.with_no_client_auth(),
    };
    Ok(TlsConnector::from(Arc::new(config)))
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let display = path.display();
    let read = |error: PemError| format!("{display}: {error}");
    let certs = CertificateDer::pem_file_iter(path)
        .map_err(read)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(read)?;
    if certs.is_empty() {
        return Err(format!("{} contains no certificates", path.display()));
    }
    Ok(certs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_verified_connector_with_default_roots() {
        assert!(connector(&TlsOptions::default()).is_ok());
    }

    #[test]
    fn rejects_unverified_tls_and_an_unreadable_ca() {
        let insecure = TlsOptions::builder()
            .allow_invalid_certificates(true)
            .build();
        let result = connector(&insecure);
        assert!(matches!(result, Err(e) if e.contains("verified TLS")));
        let file = format!("siderite-{}.pem", uuid::Uuid::new_v4());
        let missing = std::env::temp_dir().join(file);
        let ca_path = missing.clone();
        let custom = TlsOptions::builder().ca_file_path(ca_path).build();
        let result = connector(&custom);
        let path = missing.to_str().unwrap_or_default();
        assert!(matches!(result, Err(e) if e.contains(path)));
    }

    #[tokio::test]
    async fn driver_rejects_hostname_verification_override_with_rustls() {
        let options = mongodb::options::ClientOptions::parse(
            "mongodb://localhost/?tls=true&tlsAllowInvalidHostnames=true",
        )
        .await;
        assert!(options.is_err());
    }
}
