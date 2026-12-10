//! The test mode's read of the sandbox's budget of runs in flight (with
//! `CLAX_TEST_ROUTES` and the token):
//!
//! - `GET /_worker/packs`: `{budget}`, what the isolate's budget of
//!   sandboxes in flight holds and the most it held
//!   (`crate::sandbox::budget::Budget::shared`): `reserved`, `in_flight`,
//!   `peak_reserved`, `peak_in_flight` and `waited`. A test reads from it
//!   the room a run's script reserved for the library service its packs
//!   may start (`clax_bot_sandbox::Script::serves`).

use axum::body::Body;
use axum::http::{Method, Request};
use clax_http::state::AppState;
use worker::{Response, Result};

const PATH: &str = "/_worker/packs";

/// The route (see the module docs) when `on` (the test routes are on),
/// `req` is for it, and its host is not a site's; else `req` is given
/// back.
///
/// # Errors
/// `req`, given back, for a request that is not the route's.
pub async fn route(
    on: bool,
    app: &AppState,
    req: Request<Body>,
) -> std::result::Result<Result<Response>, Request<Body>> {
    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !on || req.uri().path() != PATH || app.sites().target(host).is_some() {
        return Err(req);
    }
    if !clax_http::auth::has_token(req.headers(), &app.token) {
        return Ok(Response::error("the token is required", 401));
    }
    if req.method() != Method::GET {
        return Ok(Response::error("GET", 405));
    }
    let u = crate::sandbox::budget::Budget::shared().usage();
    Ok(Response::from_json(&serde_json::json!({ "budget": {
        "reserved": u.reserved,
        "in_flight": u.in_flight,
        "peak_reserved": u.peak_reserved,
        "peak_in_flight": u.peak_in_flight,
        "waited": u.waited,
    }})))
}
