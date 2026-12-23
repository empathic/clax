//! The public host's half of the site handshake
//! ([`clax_http::site_access`]): it knows the browser, so it mints the
//! one-use code an artifact's site host redeems for a site session
//! (`crate::routes::site`, `/_clax/session`).
//!
//! - `POST /api/artifacts/<id>/site-code` (`{"next": "<path>",
//!   "partitioned": true, "state": "<state>"}`): the shell's frame, with
//!   the state its frame's `/_clax/session/start` handed it. Answers
//!   `{"src": "<site origin>/_clax/session?code=<code>&next=<path>"}`, 400
//!   without a state, 404 when the caller may not read the artifact.
//! - `POST /api/artifacts/<id>/frame-load`: on a trusted host, whether a
//!   value is the one of a page's load in a frame ([`frame_load`]).
//! - `GET /site-signin?host=<site host>&next=<path>&state=<state>`: a visit
//!   the site sent here with a state (400 without one). An unknown host is
//!   404; with no session and no link to the artifact, the sign-in page,
//!   which returns here; without the right, the artifact's page, which
//!   tells them; else a code and on to the site's `/_clax/session`. A frame
//!   is sent here too (`Sec-Fetch-Dest: iframe`: a partitioned code), a
//!   hosted Clax's fallback for a frame whose shell asked no code: its
//!   session cookie is `SameSite=Lax`, so a frame of the public origin's
//!   shell carries it; a local daemon's owner cookie is scoped to `/api`
//!   and `/a`, so a local frame needs the shell's code.
//!
//!   A local owner's top-level visit (Open raw, a typed site address)
//!   carries the owner cookie but never its proof, so it names no holder:
//!   it gets a page whose script presents the proof to `site-code` with
//!   the visit's state and goes on to the code's address (`proof_page`).
//!   The daemon's gate lets that visit through though it came from the
//!   site (`clax_http::local_trust::SITE_SIGNIN_PATH`).
//!
//! Every code is bound to its state: `/_clax/session` redeems it only
//! beside the state cookie that names it.
//!
//! Both answer `no-store` and `Referrer-Policy: no-referrer`: the code is
//! in the address they hand out.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::live_access::SeesLive;
use clax_http::site_access::{holder_reads, request_holder, safe_next, site_origin};
use clax_http::state::AppState;
use clax_store::site_sessions::Holder;
use serde::Deserialize;
use serde_json::json;

/// `POST /api/artifacts/<id>/site-code`'s body.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CodeBody {
    /// Where on the site the session starts (`/` without it).
    #[serde(default)]
    next: Option<String>,
    /// Whether the session's cookie is partitioned (the shell's frame).
    #[serde(default)]
    partitioned: bool,
    /// The handshake's state, from the frame's `/_clax/session/start`.
    #[serde(default)]
    state: Option<String>,
}

/// What a code is minted for: where it leads, whether its session is
/// partitioned, and the state it is bound to.
struct Ask<'a> {
    next: &'a str,
    partitioned: bool,
    state: &'a str,
}

/// The state a request names: 400 `invalid_args` without one.
fn state_of(state: Option<&str>) -> Result<&str, ApiError> {
    state
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_args",
                "a site code is bound to the browser's state: send the state its site handed out",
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

/// A code for `holder` (bound to `browser`) on `aid`, when they may read
/// it, and the address that redeems it for `next`; `None` when they may not
/// (or the artifact is a live page they may not see).
async fn mint(
    s: &AppState,
    headers: &HeaderMap,
    sees: &SeesLive,
    aid: ArtifactId,
    (holder, browser): (Holder, Option<String>),
    ask: Ask<'_>,
) -> Result<Option<String>, ApiError> {
    let (next, partitioned, state) = (ask.next, ask.partitioned, ask.state.to_string());
    if sees.check(&s.live_ids, aid.as_str()).is_err() {
        return Ok(None);
    }
    let (lookup, hosted) = (aid.clone(), s.hosted.is_some());
    let code = s
        .store_call(move |st| {
            st.get_artifact(&lookup)?.ok_or(CoreError::NotFound)?;
            if !holder_reads(st, hosted, &holder, &lookup)? {
                return Ok(None);
            }
            st.site_code_mint(&lookup, &holder, browser.as_deref(), partitioned, &state)
                .map(Some)
        })
        .await;
    let code = match code {
        Ok(c) => c,
        Err(e) if e.status == StatusCode::NOT_FOUND => None,
        Err(e) => return Err(e),
    };
    Ok(code.map(|c| {
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", &c)
            .append_pair("next", next)
            .finish();
        format!(
            "{}/_clax/session?{q}",
            site_origin(s, &aid, host_of(headers))
        )
    }))
}

/// `POST /api/artifacts/<id>/site-code` (see the module docs).
pub async fn site_code(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    p: Result<Path<String>, PathRejection>,
    body: Result<Json<CodeBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let aid = clax_http::headers::parse_id(&super::artifacts::path(p)?)?;
    let body = match body {
        Ok(Json(b)) => b,
        Err(e) => return Err(ApiError::bad_request("invalid_json", e.body_text())),
    };
    let next = safe_next(body.next.as_deref().unwrap_or("/"));
    let Some(holder) = request_holder(&s, &headers, &extensions) else {
        return Err(ApiError::not_found());
    };
    let state = state_of(body.state.as_deref())?;
    let ask = Ask {
        next: &next,
        partitioned: body.partitioned,
        state,
    };
    match mint(&s, &headers, &sees, aid, holder, ask).await? {
        Some(src) => Ok(private(Json(json!({"src": src})).into_response())),
        None => Err(ApiError::not_found()),
    }
}

/// `POST /api/artifacts/<id>/frame-load`'s body: what a framed page's hello
/// said.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadBody {
    /// The value of the page's load.
    value: String,
    version: u32,
    file: String,
}

/// `POST /api/artifacts/<id>/frame-load`: whether `value` is one the daemon
/// put on that file's page, on a trusted host's frame path, in the last ten
/// minutes ([`clax_http::frame_load`]). 204 when it is, 404 when it is not
/// or the caller is not the owner's browser. It changes nothing; the shell
/// takes each value for one document.
pub async fn frame_load(
    State(s): State<AppState>,
    d: DeniedToGrants,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    p: Result<Path<String>, PathRejection>,
    body: Result<Json<LoadBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let aid = clax_http::headers::parse_id(&super::artifacts::path(p)?)?;
    let body = match body {
        Ok(Json(b)) => b,
        Err(e) => return Err(ApiError::bad_request("invalid_json", e.body_text())),
    };
    let (value, file) = (body.value.as_str(), body.file.as_str());
    if clax_http::host::frames_host(&s, &headers).is_none()
        || request_holder(&s, &headers, &extensions).is_none()
        || !s.frame_loads.holds(value, aid.as_str(), body.version, file)
    {
        return Err(ApiError::not_found());
    }
    Ok(private(StatusCode::NO_CONTENT.into_response()))
}

/// `GET /site-signin`'s query.
#[derive(Deserialize)]
pub struct SigninQuery {
    host: Option<String>,
    next: Option<String>,
    state: Option<String>,
}

/// What a local owner's browser runs on [`proof_page`]: it presents the
/// proofs its origin's storage holds, by the rule the login's page uses
/// (`clax_http::local_trust::proofs_kept_js`), to `site-code` for the
/// visit's `next` and state, and goes on to the code's address; with no
/// proof, or a refusal, to the artifact's page. `__PROOFS__`, `__MAX__`
/// and `__HEADER__` are filled in from `clax_http::local_trust`.
const PROOF_SCRIPT: &str = r#"(function(){
var d=document.querySelector('meta[name="clax-site-signin"]').dataset,H=__HEADER__,P=__PROOFS__,p=[];
function back(){location.replace(d.back)}
try{p=P(localStorage,null,__MAX__).map(function(x){return x[1]})}catch(e){}
if(!p.length||typeof fetch!=="function"){back();return}
var h={"content-type":"application/json"};h[H]=p.join(",");
fetch(d.code,{method:"POST",credentials:"same-origin",cache:"no-store",headers:h,body:JSON.stringify({next:d.next,state:d.state,partitioned:false})})
.then(function(r){return r.ok?r.json():null})
.then(function(a){if(a&&typeof a.src==="string")location.replace(a.src);else back()},back)})()"#;

/// The page `GET /site-signin` answers a local owner's top-level visit
/// (Open raw, a typed site address): a navigation carries the owner
/// cookie but never its proof ([`clax_http::local_trust::UnprovenSession`]),
/// so the request names no holder. The page names nothing of the artifact
/// but its id, which the site's host carries; its one script
/// ([`PROOF_SCRIPT`]) asks `POST /api/artifacts/<aid>/site-code` with the
/// proof for a code bound to the visit's state, which only the site's
/// state cookie redeems.
fn proof_page(aid: &ArtifactId, next: &str, state: &str) -> Response {
    static SCRIPT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        use clax_http::local_trust::{MAX_PROOFS, PROOF_HEADER, proofs_kept_js};
        PROOF_SCRIPT
            .replace(
                "__HEADER__",
                &serde_json::to_string(PROOF_HEADER).expect("a string serialises"),
            )
            .replace("__MAX__", &MAX_PROOFS.to_string())
            .replace("__PROOFS__", &proofs_kept_js())
    });
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&#39;")
    };
    let nonce = clax_http::site_access::new_state();
    let back = format!("/a/{aid}");
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Opening the site</title>\
         <meta name=\"clax-site-signin\" data-code=\"{code}\" data-next=\"{next}\" data-state=\"{state}\" data-back=\"{back}\">\
         <style>:root{{color-scheme:light dark}}\
         body{{font:16px/1.5 system-ui,sans-serif;margin:0;padding:2rem 16px;background:Canvas;color:CanvasText}}</style>\
         <script nonce=\"{nonce}\">{script}</script>\
         </head><body><p>Opening the site… <a href=\"{back}\">Back to the artifact</a></p></body></html>",
        code = esc(&format!("/api/artifacts/{aid}/site-code")),
        next = esc(next),
        state = esc(state),
        back = esc(&back),
        script = SCRIPT.as_str(),
    );
    let csp = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'"
    );
    private(
        (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::X_FRAME_OPTIONS, "DENY".to_string()),
                (header::CONTENT_SECURITY_POLICY, csp),
            ],
            body,
        )
            .into_response(),
    )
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
    state_of(q.state.as_deref())?;
    let holder = request_holder(&s, &headers, &extensions);
    let signed_in = !matches!(holder, None | Some((Holder::Link, _)));
    if !signed_in && s.hosted.is_some() {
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
    // A local owner's top-level visit: the navigation carries the cookie
    // but never the proof, which the page's script presents.
    if holder.is_none()
        && s.hosted.is_none()
        && !clax_http::site_access::framed(&headers)
        && extensions
            .get::<clax_http::local_trust::UnprovenSession>()
            .is_some()
    {
        let state = state_of(q.state.as_deref())?;
        return Ok(proof_page(&aid, &next, state));
    }
    let src = match holder {
        Some(h) => {
            let ask = Ask {
                next: &next,
                partitioned: clax_http::site_access::framed(&headers),
                state: state_of(q.state.as_deref())?,
            };
            mint(&s, &headers, &sees, aid.clone(), h, ask).await?
        }
        None => None,
    };
    match src {
        Some(src) => Ok(found(&src)),
        // The artifact's own page says it is not theirs to read.
        None => Ok(found(&format!("/a/{aid}"))),
    }
}
