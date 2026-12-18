//! The public host's half of getting a pass for an artifact's site (the
//! access design of 2026-12-17, rule 11 and "Callers and routes outside the
//! rules"): it knows the browser, so it makes the browser's ticket and asks
//! the clax's shell object for a pass with it
//! (`clax_http::access_notices::pass_for_ticket`, a first pass recorded at
//! the instance first, rule 6). A browser with no session gets a link pass
//! while the clax is shared by link. The pass itself never leaves: the
//! shell object holds it for a single-use code bound to the site's state
//! (`clax_http::access_notices::hold_for_code`), and the browser is given
//! the code, which the site redeems at the shell object
//! (`crate::routes::site`'s `/_clax/session`).
//!
//! - `POST /api/artifacts/<id>/pass` (`{"state": "<state>", "ticket":
//!   "<ticket>"}`, the ticket optional): the shell page, for its frame,
//!   with the state its frame's site handed out (400 without one). Without
//!   a ticket, one for the browser's own session (a local daemon's owner
//!   browser session), else a link pass. Answers `{"code": "<code>"}`, 404
//!   when no pass is issued.
//! - `GET /site-signin?host=<site host>&next=<path>&state=<state>`: a tab
//!   the site sent here with a state (400 without one). An unknown host is
//!   404; with no session and no link to the artifact, the sign-in page,
//!   which returns here; with no pass, the artifact's page, which tells
//!   them; else on to the site's `/_clax/session?code=&state=&next=`,
//!   which sets the pass only beside the state cookie that names `state`.
//!
//! Both answer `no-store` and `Referrer-Policy: no-referrer`: a code is in
//! the address the second hands out.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::{ArtifactId, CoreError};
use clax_http::access_notices::{hold_for_code, link_pass, pass_for_ticket, ticket_for};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::live_access::SeesLive;
use clax_http::site_access::{safe_next, site_origin};
use clax_http::state::AppState;
use serde::Deserialize;
use serde_json::json;

/// `POST /api/artifacts/<id>/pass`'s body.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PassBody {
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

/// The state a request names: 400 `invalid_args` without one.
fn state_of(state: Option<&str>) -> Result<&str, ApiError> {
    state
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_args",
                "a pass is bound to the browser's state: send the state its site handed out",
            )
        })
}

/// `no-store` and no referrer: the answer carries a code.
fn private(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

fn host_of(headers: &HeaderMap) -> &str {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
}

/// A code for a pass at `aid` for the browser of `headers`, bound to site
/// state `state`: the pass by `ticket`, else by a ticket for its own
/// session, else a link pass; `None` when none is issued (or the artifact
/// is a live page it may not see).
async fn code_of(
    s: &AppState,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
    sees: &SeesLive,
    aid: &ArtifactId,
    ticket: Option<String>,
    state: &str,
) -> Result<Option<String>, ApiError> {
    if sees.check(&s.live_ids, aid.as_str()).is_err() {
        return Ok(None);
    }
    let (st, aid, headers, extensions) =
        (s.clone(), aid.clone(), headers.clone(), extensions.clone());
    let state = state.to_string();
    // The hosts' calls are not `Send` on wasm32: on a task of its own.
    let pass = clax_rt::spawn(async move {
        let ticket = match ticket {
            Some(t) => Some(t),
            None => ticket_for(&st, &headers, &extensions).await?,
        };
        let pass = match ticket {
            Some(t) => pass_for_ticket(&st, &aid, &t).await?,
            None => link_pass(&st, &aid).await?,
        };
        match pass {
            Some(p) => hold_for_code(&st, &aid, p, &state).await.map(Some),
            None => Ok(None),
        }
    })
    .await
    .map_err(|_| CoreError::TaskFailed)?;
    match pass {
        Ok(p) => Ok(p),
        Err(CoreError::NotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `POST /api/artifacts/<id>/pass` (see the module docs).
pub async fn pass(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    p: Result<Path<String>, PathRejection>,
    body: Result<Json<PassBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let aid = clax_http::headers::parse_id(&super::artifacts::path(p)?)?;
    let body = match body {
        Ok(Json(b)) => b,
        Err(e) => return Err(ApiError::bad_request("invalid_json", e.body_text())),
    };
    let state = state_of(body.state.as_deref())?;
    match code_of(&s, &headers, &extensions, &sees, &aid, body.ticket, state).await? {
        Some(code) => Ok(private(Json(json!({"code": code})).into_response())),
        None => Err(ApiError::not_found()),
    }
}

/// `GET /site-signin`'s query.
#[derive(Deserialize)]
pub struct SigninQuery {
    host: Option<String>,
    next: Option<String>,
    state: Option<String>,
}

fn found(to: &str) -> Response {
    private((StatusCode::FOUND, [(header::LOCATION, to.to_string())]).into_response())
}

/// `GET /site-signin?host=<site host>&next=<path>&state=<state>` (see the
/// module docs).
pub async fn page(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    uri: axum::http::Uri,
    q: Result<Query<SigninQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let Ok(Query(q)) = q else {
        return Err(ApiError::not_found());
    };
    let Some(target) = q.host.as_deref().and_then(|h| s.sites().target(h)) else {
        return Err(ApiError::not_found());
    };
    let aid = target.artifact;
    sees.check(&s.live_ids, aid.as_str())?;
    let next = safe_next(q.next.as_deref().unwrap_or("/"));
    let state = state_of(q.state.as_deref())?.to_string();
    let ticket = ticket_for(&s, &headers, &extensions).await?;
    if ticket.is_none() && s.hosted.is_some() {
        let lookup = aid.as_str().to_string();
        let shared = s.store_call(move |st| st.link_access(&lookup)).await?;
        if shared.is_none() {
            let here = uri
                .path_and_query()
                .map_or("/site-signin", |p| p.as_str())
                .to_string();
            let q = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("next", &here)
                .finish();
            return Ok(found(&format!("/signin?{q}")));
        }
    }
    match code_of(&s, &headers, &extensions, &sees, &aid, ticket, &state).await? {
        Some(code) => {
            let q = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("code", &code)
                .append_pair("state", &state)
                .append_pair("next", &next)
                .finish();
            let origin = site_origin(&s, &aid, host_of(&headers));
            Ok(found(&format!("{origin}/_clax/session?{q}")))
        }
        // The artifact's own page says it is not theirs to read.
        None => Ok(found(&format!("/a/{aid}"))),
    }
}
