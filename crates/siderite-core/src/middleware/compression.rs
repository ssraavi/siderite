//! Response compression (a thin, configurable wrapper over `tower-http`).

use super::adapt::{BoxService, impl_layer, wrap_engine};
use tower_http::compression::CompressionLayer;

/// Response compression (gzip and brotli, negotiated via `Accept-Encoding`).
///
/// The `compression-gzip` and `compression-br` features choose the
/// encodings (`compression` turns on both).
///
/// Tiny bodies, images and already-compressed types are left alone.
#[derive(Debug, Clone)]
pub struct Compression {
    #[cfg(feature = "compression-gzip")]
    gzip: bool,
    #[cfg(feature = "compression-br")]
    brotli: bool,
}

impl Default for Compression {
    fn default() -> Self {
        Self {
            #[cfg(feature = "compression-gzip")]
            gzip: true,
            #[cfg(feature = "compression-br")]
            brotli: true,
        }
    }
}

impl Compression {
    /// Every compiled-in encoding enabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable or disable gzip.
    #[cfg(feature = "compression-gzip")]
    #[must_use]
    pub fn gzip(mut self, enabled: bool) -> Self {
        self.gzip = enabled;
        self
    }

    /// Enable or disable brotli.
    #[cfg(feature = "compression-br")]
    #[must_use]
    pub fn brotli(mut self, enabled: bool) -> Self {
        self.brotli = enabled;
        self
    }

    fn wrap(&self, inner: BoxService) -> BoxService {
        let layer = CompressionLayer::new();
        #[cfg(feature = "compression-gzip")]
        let layer = layer.gzip(self.gzip);
        #[cfg(feature = "compression-br")]
        let layer = layer.br(self.brotli);
        wrap_engine(&layer, inner)
    }
}

impl_layer!(Compression);
