//! Reporter tokens for Clax's own pages: a queue's install tag on an
//! artifact page files into the queue with no backend of its own.
//!
//! `POST /api/queues/<qid>/page-reporter-token {public_key}` (Clax's own
//! origin, with the shell's session) → `{token, expires_at}`: a reporter
//! token of queue `qid` for the signed-in person, bound to the browser's
//! Ed25519 `public_key` (unpadded base64url) and to the request's exact
//! `Origin`, which is Clax's own ([`SameOrigin`]) and must be one the queue
//! lists. `reporter_id` is the person's public ID (never an email) and the
//! profile `{name?, github?}` is theirs, as the instance's own feedback
//! integration gives it ([`crate::integrations::feedback`]).
//!
//! Who may mint: the owner and each connected person, signed in to Clax;
//! agents are refused (403 `not_for_agents`), anyone not signed in 401, a
//! viewer who is no connected person 403 `not_a_person`. The authority is
//! the queue's own: the token is of the queue's pages grant
//! ([`clax_store::Store::page_grant`]), whose token and key no one holds.
//! Listing Clax's origin among the queue's origins is the queue admin's
//! consent; removing it stops every page mint and every page token.
//!
//! An artifact page framed on a trusted host (`/_clax/frame/<id>/…`) is
//! sandboxed: its origin is opaque, so it holds no session and sends
//! `Origin: null`. Its overlay reaches this route, and the queue's reporter
//! routes, through the shell that frames it (the shell's `reporter`
//! capability, `web/shell/src/caps/reporter.ts`), whose requests are of
//! Clax's own origin. Every page framed on that host shares the origin, so
//! a queue that lists it takes reports from any of them, as the signed-in
//! person.

use crate::integrations::feedback::{filer, reporter};
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use clax_core::audit::AuditCtx;
use clax_core::report::ReporterProfile;
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use serde::Deserialize;
use serde_json::json;

/// `POST /api/queues/<qid>/page-reporter-token` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenBody {
    public_key: String,
}

/// The request's one `Origin`; 403 `origin_required` for none (a page
/// mint is a browser's, which always sends one on a `POST`) or more.
fn origin_of(headers: &HeaderMap) -> Result<String, ApiError> {
    let mut sent = headers.get_all(header::ORIGIN).iter();
    match (sent.next().and_then(|o| o.to_str().ok()), sent.next()) {
        (Some(o), None) if o != "null" => Ok(o.to_string()),
        _ => Err(ApiError::forbidden(
            "origin_required",
            "a page's reporter token is minted for the one Origin the request carries",
        )),
    }
}

/// `POST /api/queues/<qid>/page-reporter-token {public_key}` (see the
/// module documentation).
///
/// # Errors
/// 401 without a session; 403 `not_for_agents`, `not_a_person`,
/// `forbidden_origin` (an `Origin` not Clax's own), `origin_required`, or
/// `wrong_origin` (an origin the queue does not list); 404 for no such
/// live queue; 400 `invalid_args` or `invalid_key` for a bad body.
pub async fn token(
    State(s): State<AppState>,
    Path(qid): Path<String>,
    d: DeniedToGrants,
    _o: SameOrigin,
    ctx: AuditCtx,
    headers: HeaderMap,
    req: Result<Json<TokenBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let person = filer(&d.caller(&s).await?)?;
    let origin = origin_of(&headers)?;
    let Json(b) = req.map_err(|e| ApiError::bad_request("invalid_args", e.body_text()))?;
    let (token, expires_at) = s
        .store_call(move |st| {
            let (reporter_id, profile) = reporter(st, &person)?;
            let profile = profile.map(|p| ReporterProfile {
                name: p.name,
                github: p.github,
                ..ReporterProfile::default()
            });
            let grant = st.page_grant(&ctx, &qid, &origin)?;
            st.mint_named_reporter_token(
                &grant,
                &reporter_id,
                None,
                &origin,
                &b.public_key,
                profile.as_ref(),
            )
        })
        .await?;
    let mut res = Json(json!({"token": token.expose(), "expires_at": expires_at})).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
