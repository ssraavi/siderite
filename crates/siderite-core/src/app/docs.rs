//! The OpenAPI document and documentation UI routes (`openapi` feature).

use super::{App, ServerError};
use axum::routing::MethodRouter;
use siderite_openapi::ui;
use std::sync::Arc;

/// The documentation router, if the app serves one.
type Docs = Result<Option<axum::Router>, ServerError>;

/// The routes serving the OpenAPI JSON, Swagger UI and ReDoc pages.
///
/// Args:
///     app: The validated root app.
///
/// Returns:
///     The router of the documentation routes, or `None` when
///     `DocsConfig::openapi_url` is unset.
///
/// # Errors
/// `ServerError::Configuration` when the document cannot be built.
pub(super) fn routes(app: &App) -> Docs {
    let openapi = app.openapi().map_err(config)?;
    let Some(spec_url) = app.docs.openapi_url.as_deref() else {
        return Ok(None);
    };
    let json = serde_json::to_string(&openapi).map_err(config)?;
    let title = &app.meta.title;
    let html = "text/html; charset=utf-8";
    let spec = static_route("application/json", json);
    let mut router = axum::Router::new().route(spec_url, spec);
    if let Some(url) = &app.docs.swagger_url {
        let page = ui::swagger_ui_html(title, spec_url);
        router = router.route(url, static_route(html, page));
    }
    if let Some(url) = &app.docs.redoc_url {
        let page = ui::redoc_html(title, spec_url);
        router = router.route(url, static_route(html, page));
    }
    // Docs routes sit outside the DI layer, which records the matched
    // route for request logging, so they record it themselves.
    let noted = axum::middleware::from_fn(
        |req: axum::extract::Request, next: axum::middleware::Next| {
            let (parts, body) = req.into_parts();
            crate::middleware::note_matched_path(&parts.extensions);
            next.run(axum::extract::Request::from_parts(parts, body))
        },
    );
    Ok(Some(router.route_layer(noted)))
}

/// A configuration error from any displayable error.
///
/// Args:
///     err: The underlying error.
///
/// Returns:
///     `ServerError::Configuration` with its message.
fn config(err: impl std::fmt::Display) -> ServerError {
    ServerError::Configuration(err.to_string())
}

/// A `GET` route answering with a fixed body.
///
/// Args:
///     content_type: The `Content-Type` of the body.
///     body: The response body.
///
/// Returns:
///     The method router.
fn static_route(content_type: &'static str, body: String) -> MethodRouter {
    let body: Arc<str> = body.into();
    let header = http::HeaderValue::from_static(content_type);
    axum::routing::get(move || {
        let body = axum::body::Body::from(body.to_string());
        let header = header.clone();
        async move {
            let mut resp = axum::response::Response::new(body);
            resp.headers_mut()
                .insert(http::header::CONTENT_TYPE, header);
            resp
        }
    })
}
