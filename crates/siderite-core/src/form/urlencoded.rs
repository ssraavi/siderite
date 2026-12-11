//! URL-encoded form bodies.

use crate::body::Body;
use crate::error::ApiError;
use crate::extract::{FromRequest, Request, invalid, validated};
use http::StatusCode;
use serde::de::DeserializeOwned;
use siderite_openapi::{Operation, Schema, SchemaRegistry};
use siderite_validation::{Validate, ValidationContext, text_pairs_to_value};

/// URL-encoded form body (`application/x-www-form-urlencoded`).
///
/// `T` is deserialized from the request body. A wrong `Content-Type` yields
/// `415`; malformed or semantically invalid fields yield `422` with code
/// `form_invalid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Form<T>(pub T);

impl<T> FromRequest for Form<T>
where
    T: DeserializeOwned + Send + Schema + Validate + 'static,
{
    async fn from_request(req: Request) -> Result<Self, ApiError> {
        use axum::extract::FromRequest as _;
        use axum::extract::rejection::FormRejection;
        match axum::Form::<Vec<(String, String)>>::from_request(req.map(Body::into_inner), &())
            .await
        {
            Ok(axum::Form(pairs)) => validated(
                text_pairs_to_value(pairs),
                ValidationContext::for_text().at_root("body"),
            )
            .map(Form),
            Err(rejection) => {
                let message = rejection.body_text();
                Err(match rejection {
                    FormRejection::FailedToDeserializeForm(_)
                    | FormRejection::FailedToDeserializeFormBody(_) => {
                        invalid("body", "form_invalid", message)
                    }
                    FormRejection::InvalidFormContentType(_) => {
                        ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, message)
                    }
                    FormRejection::BytesRejection(rejection) => {
                        ApiError::new(rejection.status(), message)
                    }
                    other => ApiError::new(other.status(), message),
                })
            }
        }
    }

    fn describe(op: &mut Operation, registry: &mut SchemaRegistry) {
        let schema = registry.subschema::<T>();
        op.set_request_body("application/x-www-form-urlencoded", schema, true);
    }
}
