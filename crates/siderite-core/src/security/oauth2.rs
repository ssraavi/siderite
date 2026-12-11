//! The OAuth2 password flow: bearer-token extraction.
//!
//! Password-flow types are legacy compatibility. New OAuth applications use
//! authorization code with PKCE; extraction does not validate access tokens.

use super::{bearer_token, document_scheme};
use crate::error::ApiError;
use crate::extract::FromRequestParts;
use http::request::Parts;
use serde_json::{Map, Value, json};
use siderite_openapi::{Operation, SchemaRegistry};
use std::fmt;
use std::marker::PhantomData;

/// Describes one OAuth2 password-flow scheme; implement on a marker type.
pub trait OAuth2Spec: Send + Sync + 'static {
    /// URL of the token endpoint. With `forms`, that route can take an
    /// `OAuth2PasswordRequestForm`.
    const TOKEN_URL: &'static str;
    /// `(scope, description)` pairs the API understands.
    const SCOPES: &'static [(&'static str, &'static str)];
    /// Name under `components.securitySchemes`.
    const SCHEME: &'static str;
}

/// Bearer token for an OAuth2 password flow described by `S`.
///
/// Reads `Authorization: Bearer <token>`; missing or malformed headers yield
/// `401` with `WWW-Authenticate: Bearer`. The token is not validated.
pub struct OAuth2PasswordBearer<S: OAuth2Spec> {
    /// The raw token, without the `Bearer` prefix.
    pub token: String,
    spec: PhantomData<fn() -> S>,
}

impl<S: OAuth2Spec> OAuth2PasswordBearer<S> {
    /// Wrap a token value.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            spec: PhantomData,
        }
    }
}

impl<S: OAuth2Spec> fmt::Debug for OAuth2PasswordBearer<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuth2PasswordBearer")
            .field("scheme", &S::SCHEME)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

impl<S: OAuth2Spec> Clone for OAuth2PasswordBearer<S> {
    fn clone(&self) -> Self {
        Self::new(self.token.clone())
    }
}

impl<S: OAuth2Spec> FromRequestParts for OAuth2PasswordBearer<S> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self, ApiError> {
        bearer_token(parts).map(Self::new)
    }

    fn describe(op: &mut Operation, registry: &mut SchemaRegistry) {
        let scopes: Map<String, Value> = S::SCOPES
            .iter()
            .map(|(scope, description)| ((*scope).to_owned(), json!(description)))
            .collect();
        document_scheme(
            op,
            registry,
            S::SCHEME,
            json!({
                "type": "oauth2",
                "flows": {"password": {"tokenUrl": S::TOKEN_URL, "scopes": scopes}},
            }),
            &[],
        );
    }
}
