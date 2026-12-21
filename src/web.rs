//! The embedded browser control panel.
//!
//! The frontend is built by `web/` (Bun + Vite) in `build.rs` and embedded into
//! the binary with `include_dir!`. These routes are merged *outside* the API's
//! stats, CORS and admin-auth layers: the page and its hashed assets are
//! public, same-origin resources, while every `/admin/*` call the page makes
//! still goes through the normal admin gate and is counted by stats.
//!
//! The panel is a single page at `/`. There is no client-side router, so no
//! SPA fallback is installed: unknown paths stay 404s. `/theme-init.js` is the
//! one unhashed public script; it resolves the stored theme and language before
//! first paint. Everything under `/assets/` is content-hashed and immutable.

use axum::Router;
use axum::body::Body;
use axum::http::header::{self, HeaderValue};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use include_dir::{Dir, include_dir};

use crate::api::AppState;

/// The Vite output directory, embedded at compile time by `build.rs`.
static ASSETS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/web/dist");

/// Hashed assets never change under the same URL.
const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// The HTML shell and the unhashed bootstrap script revalidate every load.
const CACHE_REVALIDATE: &str = "no-cache";

/// Self-only policy: no inline scripts, no external hosts, no framing.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'";

/// The panel routes. They are stateless and mounted with the API's state so one
/// `Router<AppState>` can serve both halves.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/theme-init.js", get(theme_init))
        .route("/assets/{*path}", get(asset))
}

/// `GET /`: the single-page shell.
async fn index() -> Response {
    serve(
        "index.html",
        "text/html; charset=utf-8",
        CACHE_REVALIDATE,
        true,
    )
}

/// `GET /theme-init.js`: the pre-paint theme/language bootstrap.
async fn theme_init() -> Response {
    serve(
        "theme-init.js",
        "text/javascript; charset=utf-8",
        CACHE_REVALIDATE,
        false,
    )
}

/// `GET /assets/*`: a content-hashed Vite asset.
async fn asset(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    serve(path, content_type(path), CACHE_IMMUTABLE, false)
}

/// Serves one embedded file with the panel's cache and safety headers.
fn serve(path: &str, mime: &'static str, cache: &'static str, with_csp: bool) -> Response {
    let Some(file) = ASSETS.get_file(path) else {
        return not_found();
    };
    let mut response = (StatusCode::OK, Body::from(file.contents().to_vec())).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // The panel is an operator surface, never a search result. Keep crawlers
    // away even on deployments where the page is reachable from the internet.
    headers.insert(
        header::HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    if with_csp {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        );
    }
    response
}

/// Unknown embedded paths are ordinary 404s; nothing falls back to the shell.
fn not_found() -> Response {
    let mut response = (StatusCode::NOT_FOUND, "not found").into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The MIME type for one built file, by extension. The set is deliberately
/// small: it is exactly what Vite emits for this panel plus common icon/font
/// formats, and anything else is served as opaque bytes.
fn content_type(path: &str) -> &'static str {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("json" | "map") => "application/json",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_asset_types_match_their_extensions() {
        assert_eq!(
            content_type("assets/index-abc.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type("assets/index-abc.css"),
            "text/css; charset=utf-8"
        );
        assert_eq!(content_type("assets/logo.svg"), "image/svg+xml");
        assert_eq!(content_type("favicon.ico"), "image/x-icon");
        assert_eq!(
            content_type("theme-init.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("fonts/x.woff2"), "font/woff2");
        assert_eq!(content_type("mystery.bin"), "application/octet-stream");
    }
}
