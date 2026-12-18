//! An artifact's site: what its site host (`<id>.<site domain>`,
//! `<id>.localhost:<port>` on a local daemon, [`clax_http::host`]) serves.
//! The host alone names the artifact ([`SiteRequest`]); no path does.
//!
//! - `/…`: the current version's files (`/` is its `index.html`),
//!   revalidated on every load, with an `ETag`.
//! - `/_clax/v/<n>/…`: version `n`'s files, for review of older versions.
//! - `/_clax/draft/<agent>/<token>/…`: a draft revision
//!   ([`super::drafts`]), its token its capability.
//! - `/_clax/blob/<asset ID>`: an asset of this artifact, and no other's.
//! - `/_clax/healthz`: health, on any well-formed site host, whether or not
//!   its artifact exists: it says nothing of the artifact.
//! - `/_clax/session?pass=&state=&next=` (a tab) and `POST /_clax/session`
//!   (the shell's frame): sets a pass as the site's cookie beside the
//!   browser's state cookie ([`clax_http::site_access`]);
//!   `/_clax/session/start?next=` begins a frame's handshake with a state.
//! - `/_clax/api/…`: the page runtime's backend, on this artifact alone
//!   ([`super::site_api`]).
//! - `/_clax/…`: the UI's files and the bridge (`crate::shell::static_file`);
//!   any other `/_clax/` path is 404.
//! - On a legacy artifact (`Artifact::legacy_paths`) `/_blob/<asset ID>` is
//!   its assets' too, as its pages name them; on any other, `_blob/` is the
//!   artifact's own path.
//! - `/_blob/<this artifact's ID>/<asset ID>`, the address a local daemon
//!   gave a page for its own asset before each artifact had a site (and
//!   pages and their documents keep): this artifact's asset, as
//!   `/_clax/blob/<asset ID>`. With another artifact's ID it is 404 on a
//!   legacy artifact and the current version's file on any other.
//!
//! Every route but health, the session's and the UI's files is decided by the
//! artifact's access (`clax_http::site_access::site_access_layer`); before
//! that, a live page's site answers 404 to a caller that may not see live
//! pages (`clax_http::live_access::sees_live_pages`), as a missing one does.
//!
//! On a clax's own server, which serves the site from a copy of its rows
//! (`clax_http::site_host`), an asset uploaded or deleted, a draft's file
//! and the page runtime's read of its artifact are the instance's to
//! answer: once the access check let the
//! caller in, they are handed to the instance with that caller
//! (`clax_http::clax_link`), which serves them as this module does
//! ([`serve_handed`]).

use super::{assets, content, drafts, health};
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use clax_core::publish::INDEX;
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::host::SiteRequest;
use clax_http::live_access::{SeesLive, sees_live_pages};
use clax_http::state::AppState;

/// The site routes, mounted for a request that carries [`SiteRequest`]
/// (`crate::router`).
pub fn site_routes(state: &AppState) -> Router<AppState> {
    // What the artifact's access decides (`site_access_layer`), after a
    // live page is hidden from who may not see it (the later route layer
    // is outermost).
    let site = Router::new()
        .route("/", get(current_index))
        .route("/_clax/v/{n}", get(version_slash))
        .route("/_clax/v/{n}/", get(version_index))
        .route("/_clax/v/{n}/{*path}", get(version_file))
        .route("/_clax/draft/{agent}/{token}", get(draft_slash))
        .route("/_clax/draft/{agent}/{token}/", get(draft_index))
        .route("/_clax/draft/{agent}/{token}/{*path}", get(draft_file))
        .route("/_clax/blob/{asset_id}", get(blob))
        .route("/_blob/{asset_id}", get(legacy_blob))
        .route("/_blob/{asset_id}/{asset}", get(scoped_blob))
        .route("/{*path}", get(current_file))
        .merge(super::site_api::routes(state))
        // Inside the access check: what a clax's own server cannot answer
        // goes to the instance with the caller it found.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            hand_to_instance,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            clax_http::site_access::site_access_layer,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            hide_live_site,
        ));
    Router::new()
        // A deploy probes it from anywhere, and the shell from its own
        // origin.
        .route(
            "/_clax/healthz",
            get(health::healthz).layer(
                tower_http::cors::CorsLayer::new()
                    .allow_origin(tower_http::cors::Any)
                    .allow_methods(tower_http::cors::Any),
            ),
        )
        .route("/_clax/session", get(session).post(session_post))
        .route("/_clax/session/start", get(session_start))
        .route("/_clax/{*path}", get(crate::shell::static_file))
        .merge(site)
        .fallback(|| async { ApiError::not_found() })
        .layer(clax_http::http_cache::compression())
}

/// `/_clax/session?pass=<pass>&state=<state>&next=<path>`: a tab's pass,
/// from the public host's `/site-signin`, which the site sent there with
/// `state`. Sets it as the site cookie only when `state` is the browser's
/// state cookie (so a pass cannot be planted in another browser), clears
/// the state, and redirects to `next`, a path on this host
/// ([`clax_http::site_access::safe_next`]). Anything else sets nothing and
/// sends the browser to `/site-signin` for `next`
/// ([`clax_http::site_access::signin`]).
async fn session(
    State(s): State<AppState>,
    headers: HeaderMap,
    q: Query<SessionQuery>,
) -> Result<Response, ApiError> {
    use axum::http::{HeaderValue, StatusCode, header};
    use clax_http::site_access as sa;
    let next = sa::safe_next(q.next.as_deref().unwrap_or("/"));
    let secure = sa::secure(&s);
    let (Some(pass), Some(state)) = (q.pass.as_deref(), q.state.as_deref()) else {
        return Ok(sa::signin(&s, &headers, &next));
    };
    if !state_matches(&headers, secure, state) || pass.is_empty() {
        return Ok(sa::signin(&s, &headers, &next));
    }
    let mut res = (StatusCode::FOUND, [(header::LOCATION, next)]).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // A frame's sign-in (its pass's re-proof due, rule 11) keeps its
    // cookie partitioned, as the frame's handshake set it.
    let framed = headers
        .get("sec-fetch-dest")
        .is_some_and(|v| v.as_bytes() == b"iframe");
    h.insert(header::SET_COOKIE, sa::pass_cookie(secure, framed, pass));
    h.append(header::SET_COOKIE, sa::clear_state_cookie(secure, framed));
    Ok(res)
}

/// Whether `state` is the browser's state cookie.
fn state_matches(headers: &HeaderMap, secure: bool, state: &str) -> bool {
    clax_http::site_access::state_in(headers, secure)
        .is_some_and(|held| clax_core::secret::constant_time_eq(held.as_bytes(), state.as_bytes()))
}

/// `/_clax/session`'s query.
#[derive(serde::Deserialize)]
struct SessionQuery {
    pass: Option<String>,
    state: Option<String>,
    next: Option<String>,
}

/// `POST /_clax/session` `{pass, state}`: the shell's frame posts the pass
/// the shell handed it (`/_clax/session/start`'s page), which is set as
/// the site's partitioned cookie only when `state` is the browser's state
/// cookie: 204; else 403 `state_mismatch`, or 400 `invalid_args` for a
/// body that is not that JSON. The state stays, as another tab's frame may
/// be at its handshake with it. The body is read as JSON whatever its
/// `Content-Type`: an app's content frame relays none
/// (`clax_embed::core::admit`).
async fn session_post(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    use axum::http::{HeaderValue, StatusCode, header};
    use clax_http::site_access as sa;
    let body: PassBody = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("invalid_args", "the body is {pass, state}"))?;
    let secure = sa::secure(&s);
    if body.pass.is_empty() || !state_matches(&headers, secure, &body.state) {
        return Err(ApiError::forbidden(
            "state_mismatch",
            "a pass is set only beside the state its handshake started with",
        ));
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::SET_COOKIE,
        sa::pass_cookie(secure, true, &body.pass),
    );
    Ok(res)
}

/// `POST /_clax/session`'s body.
#[derive(serde::Deserialize)]
struct PassBody {
    pass: String,
    state: String,
}

/// `/_clax/session/start?next=<path>`: the framed handshake's first step.
/// Sets the browser's state ([`clax_http::site_access::state_for`]) in the
/// partitioned state cookie and answers a page that
/// hands the state to the shell framing it (`postMessage` of `{type:
/// "clax:site-state", state, next}` to the shell's origins alone,
/// [`clax_http::site_access::shell_origins`]: the public origin, or a local
/// daemon's loopback names), which gets a ticket and a pass from the
/// public origin and hands the pass back (`{type: "clax:site-pass",
/// pass}`, from one of those origins alone); the page posts it to
/// `/_clax/session` with its state and goes on to `next` once it is set,
/// and tells the shell (`{type: "clax:site-pass-set", ok}`). The page runs
/// only its own script (a nonce), reaches only its own site, and only the
/// shell may frame it.
async fn session_start(
    State(s): State<AppState>,
    headers: HeaderMap,
    q: Query<StartQuery>,
) -> Response {
    use axum::http::{HeaderValue, header};
    use clax_http::site_access as sa;
    let next = sa::safe_next(q.next.as_deref().unwrap_or("/"));
    let state = sa::state_for(&headers, sa::secure(&s));
    let nonce = sa::new_state();
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let shells = sa::shell_origins(&s, host);
    let message = serde_json::json!({"type": "clax:site-state", "state": state, "next": next});
    // Inside a script element: no `<` may close it. A post to an origin
    // that is not the parent's is dropped.
    let script = |v: &serde_json::Value| v.to_string().replace('<', "\\u003c");
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><script nonce=\"{nonce}\">const S={},M={};\
addEventListener(\"message\",e=>{{if(e.source!==parent||!S.includes(e.origin)||!e.data||e.data.type!==\"clax:site-pass\"||typeof e.data.pass!==\"string\")return;\
fetch(\"/_clax/session\",{{method:\"POST\",credentials:\"same-origin\",headers:{{\"content-type\":\"application/json\"}},body:JSON.stringify({{pass:e.data.pass,state:M.state}})}})\
.then(r=>r.ok,()=>!1).then(ok=>{{parent.postMessage({{type:\"clax:site-pass-set\",ok}},e.origin);if(ok)location.replace(M.next)}})}});\
for(const o of S)parent.postMessage(M,o);</script>",
        script(&serde_json::json!(shells)),
        script(&message),
    );
    let mut res = axum::response::Html(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; frame-ancestors {}",
        shells.join(" ")
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    h.insert(
        header::SET_COOKIE,
        sa::state_cookie(sa::secure(&s), true, &state),
    );
    res
}

/// `/_clax/session/start`'s query.
#[derive(serde::Deserialize)]
struct StartQuery {
    next: Option<String>,
}

/// On a clax's own server (`AppState::instance_link`), a site request it
/// cannot answer from its copy (`clax_http::clax_link::handed`: an asset
/// uploaded or deleted, a draft's file, the page runtime's read of its
/// artifact) is handed to the instance with the caller the site's access
/// check found, and the instance's answer is its answer, its
/// `Content-Security-Policy` the one the instance's site layer gave it. Every other request, and every request on any other server,
/// goes on.
async fn hand_to_instance(
    State(s): State<AppState>,
    site: Extension<SiteRequest>,
    req: Request,
    next: Next,
) -> Response {
    let link = match &s.instance_link {
        Some(l) if clax_http::clax_link::handed(req.method().as_str(), req.uri().path()) => {
            l.clone()
        }
        _ => return next.run(req).await,
    };
    let Some(caller) = req
        .extensions()
        .get::<clax_http::site_access::SiteCaller>()
        .cloned()
    else {
        return next.run(req).await;
    };
    let aid = site.artifact.clone();
    match clax_rt::spawn(async move { link.hand(&aid, &caller, req).await }).await {
        // The instance's site layer set its policy: this one adds none.
        Ok(mut res) => {
            res.extensions_mut()
                .insert(clax_http::content_policy::ContentPolicySet);
            res
        }
        Err(_) => ApiError::from(CoreError::TaskFailed).into_response(),
    }
}

/// A live page's site is 404 to a caller that may not see live pages.
async fn hide_live_site(
    State(s): State<AppState>,
    site: Extension<SiteRequest>,
    req: Request,
    next: Next,
) -> Response {
    if s.live_ids.contains(site.artifact.as_str())
        && !sees_live_pages(req.headers(), req.extensions(), &s.token)
    {
        return ApiError::from(CoreError::NotFound).into_response();
    }
    next.run(req).await
}

/// A path parameter that does not parse names nothing on a site: 404.
fn param<T>(p: Result<Path<T>, PathRejection>) -> Result<T, ApiError> {
    p.map(|Path(v)| v).map_err(|_| ApiError::not_found())
}

/// A version segment in its one form, `n.to_string()` (no sign, no leading
/// zero); any other names nothing: 404.
fn version(seg: &str) -> Result<u32, ApiError> {
    seg.parse::<u32>()
        .ok()
        .filter(|n| n.to_string() == seg)
        .ok_or_else(ApiError::not_found)
}

/// The artifact's current version: 404 when it does not exist (or has none).
async fn current_of(s: &AppState, id: &ArtifactId) -> Result<u32, ApiError> {
    let id = id.clone();
    let n = s
        .store_call(move |st| {
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            Ok(a.current_version)
        })
        .await?;
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(n)
}

/// `/`: the current version's `index.html`.
async fn current_index(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let n = current_of(&s, &site.artifact).await?;
    content::serve_version(&s, site.artifact.clone(), n, INDEX.into(), true, &req).await
}

/// `/<path>`: a file of the current version; `/index.html` is `/`.
async fn current_file(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let rel = param(p)?;
    serve_current(&s, &site, rel, &req).await
}

async fn serve_current(
    s: &AppState,
    site: &Extension<SiteRequest>,
    rel: String,
    req: &HeaderMap,
) -> Result<Response, ApiError> {
    if rel == INDEX {
        return Ok(Redirect::permanent("./").into_response());
    }
    let n = current_of(s, &site.artifact).await?;
    serve_file(s, &site.artifact, n, rel, true, req).await
}

/// File `rel` of version `n` ([`content::serve_version`]). A quickstart
/// seeded into a gallery ships without the reel, so on a hosted daemon that
/// serves the landing page's reel elsewhere, a reel file the version lacks
/// redirects there, as the landing page's does
/// ([`crate::hosted::reel_elsewhere`]): the page plays what `/start/` plays.
async fn serve_file(
    s: &AppState,
    artifact: &ArtifactId,
    n: u32,
    rel: String,
    current: bool,
    req: &HeaderMap,
) -> Result<Response, ApiError> {
    let elsewhere = crate::hosted::reel_elsewhere(s, &rel);
    let served = content::serve_version(s, artifact.clone(), n, rel, current, req).await;
    let missing = matches!(&served, Err(e) if e.status == StatusCode::NOT_FOUND);
    if let (true, Some(to)) = (missing, elsewhere) {
        let id = artifact.as_str().to_string();
        if s.store_call(move |st| st.is_quickstart(&id)).await? {
            return Ok(Redirect::temporary(&to).into_response());
        }
    }
    served
}

/// `/_clax/v/<n>`: the version's root, with its slash.
async fn version_slash(
    d: DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
) -> Result<Redirect, ApiError> {
    d.refuse_agents()?;
    let n = version(&param(p)?)?;
    Ok(Redirect::permanent(&format!("{n}/")))
}

/// `/_clax/v/<n>/`: version `n`'s `index.html`.
async fn version_index(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let n = version(&param(p)?)?;
    content::serve_version(&s, site.artifact.clone(), n, INDEX.into(), false, &req).await
}

/// `/_clax/v/<n>/<path>`: a file of version `n`; `index.html` redirects to
/// the version's root.
async fn version_file(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let (n, rel) = param(p)?;
    let n = version(&n)?;
    if rel == INDEX {
        return Ok(Redirect::permanent("./").into_response());
    }
    serve_file(&s, &site.artifact, n, rel, false, &req).await
}

/// `/_clax/draft/<agent>/<token>`: the draft's root, with its slash.
async fn draft_slash(
    d: DeniedToGrants,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Redirect, ApiError> {
    d.refuse_agents()?;
    let (_, token) = param(p)?;
    if !clax_core::drafts::is_token(&token) {
        return Err(ApiError::not_found());
    }
    Ok(Redirect::permanent(&format!("{token}/")))
}

/// `/_clax/draft/<agent>/<token>/`: the draft's `index.html`.
async fn draft_index(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let (agent, token) = param(p)?;
    drafts::serve(
        &s,
        site.artifact.as_str(),
        &agent,
        &token,
        INDEX.into(),
        &req,
    )
    .await
}

/// `/_clax/draft/<agent>/<token>/<path>`: a file of the draft revision.
async fn draft_file(
    State(s): State<AppState>,
    d: DeniedToGrants,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let (agent, token, rel) = param(p)?;
    drafts::serve(&s, site.artifact.as_str(), &agent, &token, rel, &req).await
}

/// `/_clax/blob/<asset ID>`: the asset's bytes, when it is this artifact's.
async fn blob(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let asset_id = param(p)?;
    assets::serve_blob(&s, sees, asset_id, site.artifact.clone(), &req).await
}

/// `/_blob/<asset ID>`: on a legacy artifact's site, its asset's bytes, as
/// [`blob`]; on any other, the current version's file `_blob/<asset ID>`.
async fn legacy_blob(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let asset_id = param(p)?;
    let id = site.artifact.clone();
    let legacy = s
        .store_call(move |st| Ok(st.get_artifact(&id)?.is_some_and(|a| a.legacy_paths)))
        .await?;
    if legacy {
        return assets::serve_blob(&s, sees, asset_id, site.artifact.clone(), &req).await;
    }
    serve_current(&s, &site, format!("_blob/{asset_id}"), &req).await
}

/// `/_blob/<artifact ID>/<asset ID>`: with this site's artifact's ID, its
/// asset's bytes, as [`blob`]. With any other, 404 on a legacy artifact
/// (whose site reserves `/_blob/`), else the current version's file
/// `_blob/<artifact ID>/<asset ID>`.
async fn scoped_blob(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    site: Extension<SiteRequest>,
    req: HeaderMap,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let (aid, asset_id) = param(p)?;
    if aid == site.artifact.as_str() {
        return assets::serve_blob(&s, sees, asset_id, site.artifact.clone(), &req).await;
    }
    let id = site.artifact.clone();
    let legacy = s
        .store_call(move |st| Ok(st.get_artifact(&id)?.is_some_and(|a| a.legacy_paths)))
        .await?;
    if legacy {
        return Err(ApiError::not_found());
    }
    serve_current(&s, &site, format!("_blob/{aid}/{asset_id}"), &req).await
}

/// The instance's half of a site request a clax's own server handed over
/// (`clax_http::clax_link`): served by `router`, the instance's own, as its
/// site host serves it, for `caller`, whom the site's access check takes
/// in place of the request's cookies once they still read the artifact
/// (`clax_http::clax_link::HandedCaller`; else 403 `not_admitted`). Only a
/// request a clax hands over (`clax_http::clax_link::handed`) is served,
/// any other is 404, and only on artifact `aid`'s own site host: a `Host`
/// that is any other is 403 `another_artifact`.
pub async fn serve_handed(
    router: &Router,
    s: &AppState,
    aid: &ArtifactId,
    caller: clax_http::site_access::SiteCaller,
    mut req: Request,
) -> Response {
    use tower::ServiceExt as _;
    if !clax_http::clax_link::handed(req.method().as_str(), req.uri().path()) {
        return ApiError::not_found().into_response();
    }
    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if s.sites().target(host).is_none_or(|t| t.artifact != *aid) {
        return ApiError::forbidden(
            "another_artifact",
            "a request handed over is served on its own artifact's site host alone",
        )
        .into_response();
    }
    req.extensions_mut()
        .insert(clax_http::clax_link::HandedCaller(caller));
    match router.clone().oneshot(req).await {
        Ok(res) => res,
        Err(never) => match never {},
    }
}
