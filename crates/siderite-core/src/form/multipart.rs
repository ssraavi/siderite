//! `multipart/form-data` bodies.

use crate::body::Body;
use crate::error::ApiError;
use crate::extract::{FromRequest, Request};
use bytes::Bytes;
use http::StatusCode;
use siderite_openapi::{Operation, SchemaObject, SchemaRegistry};

/// Default maximum size of a `multipart/form-data` body (10 MiB).
pub const DEFAULT_MULTIPART_LIMIT: usize = 10 * 1024 * 1024;

/// Multipart form body (`multipart/form-data`).
///
/// Bodies larger than [`DEFAULT_MULTIPART_LIMIT`] are rejected with `413`
/// when the stream is read. A wrong `Content-Type` yields `415`.
#[derive(Debug)]
pub struct Multipart {
    inner: axum::extract::Multipart,
}

impl FromRequest for Multipart {
    async fn from_request(mut req: Request) -> Result<Self, ApiError> {
        let content_type = req
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !content_type
            .to_ascii_lowercase()
            .starts_with("multipart/form-data")
        {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "multipart requests must have Content-Type: multipart/form-data",
            ));
        }
        axum::extract::DefaultBodyLimit::max(DEFAULT_MULTIPART_LIMIT).apply(&mut req);
        use axum::extract::FromRequest as _;
        match axum::extract::Multipart::from_request(req.map(Body::into_inner), &()).await {
            Ok(inner) => Ok(Self { inner }),
            Err(rejection) => Err(ApiError::bad_request(rejection.body_text())),
        }
    }

    fn describe(op: &mut Operation, _registry: &mut SchemaRegistry) {
        op.set_request_body("multipart/form-data", SchemaObject::of_type("object"), true);
    }
}

impl Multipart {
    /// Yield the next field in the multipart stream.
    ///
    /// # Errors
    /// Returns [`ApiError`] if the stream is malformed or exceeds the size
    /// limit (`413`).
    pub async fn next_field(&mut self) -> Result<Option<MultipartField<'_>>, ApiError> {
        match self.inner.next_field().await {
            Ok(Some(field)) => Ok(Some(MultipartField { inner: field })),
            Ok(None) => Ok(None),
            Err(err) => Err(multipart_error(err)),
        }
    }
}

/// One field of a [`Multipart`] body.
#[derive(Debug)]
pub struct MultipartField<'a> {
    inner: axum::extract::multipart::Field<'a>,
}

impl MultipartField<'_> {
    /// The field's `name` from `Content-Disposition`, if present.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.inner.name()
    }

    /// The field's `filename` from `Content-Disposition`, if present.
    #[must_use]
    pub fn file_name(&self) -> Option<&str> {
        self.inner.file_name()
    }

    /// The field's `Content-Type`, if present.
    #[must_use]
    pub fn content_type(&self) -> Option<&str> {
        self.inner.content_type()
    }

    /// Collect the field's bytes.
    ///
    /// # Errors
    /// Returns [`ApiError`] if reading fails or the body exceeds the size
    /// limit (`413`).
    pub async fn bytes(self) -> Result<Bytes, ApiError> {
        self.inner.bytes().await.map_err(multipart_error)
    }

    /// Collect the field as UTF-8 text.
    ///
    /// # Errors
    /// Returns [`ApiError`] if reading fails, the body exceeds the size
    /// limit (`413`), or the bytes are not valid UTF-8.
    pub async fn text(self) -> Result<String, ApiError> {
        self.inner.text().await.map_err(multipart_error)
    }
}

fn multipart_error(err: axum::extract::multipart::MultipartError) -> ApiError {
    ApiError::new(err.status(), err.body_text())
}
