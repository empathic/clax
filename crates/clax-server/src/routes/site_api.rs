//! The page runtime's backend on an artifact's own site host:
//! `/_clax/api/…`, scoped by the host to its artifact
//! ([`clax_http::host::SiteRequest`]). No path, query or body field names an
//! artifact: each route is the public host's `/api/artifacts/<id>/…` route
//! with the host's artifact as `<id>`, with the same request and response
//! bodies, but those the table names the site's alone.
//!
//! | `/_clax/api/…` | Methods | The route it is |
//! |---|---|---|
//! | `docs/<path>` | `GET` `PUT` `PATCH` `DELETE` | `/api/artifacts/<id>/docs/<path>` |
//! | `docs` | `GET` (a query) | `/api/artifacts/<id>/docs` |
//! | `docs:batch`, `docs:acquire`, `docs:str_replace` | `POST` | `/api/artifacts/<id>/docs:…` |
//! | `assets` | `POST` (an upload), `GET` (the list) | `/api/artifacts/<id>/assets` |
//! | `assets/<asset ID>` | `DELETE` | `/api/artifacts/<id>/assets/<asset ID>` (an asset of `<id>`'s alone) |
//! | `room` | `GET` (a WebSocket) | `/api/artifacts/<id>/room` |
//! | `artifact` | `GET`, `HEAD` | `/api/artifacts/<id>`, its `capabilities` the declaration in force ([`in_force_as_declared`]; a `HEAD` answer without the `ETag` and `Content-Length` of the full one) |
//! | `whoami` | `GET` | `{kind, id?, name?, level, can_edit, answers_for}` ([`whoami`]) |
//! | `analytics` | `POST` | a page view the bridge reports; 204, counted or not ([`page_view`]) |
//! | `read/<source>/docs`, `read/<source>/docs/<path>` | `GET` | `/api/artifacts/<source>/docs…` read for this artifact (`X-Clax-Reader`, [`read_source`]) |
//! | `docs:collections` | `GET` | the site's alone: `{collections: [path]}`, the collections holding a document the caller may read ([`docs::readable_collections`]; the public host's `docs:collections` is the owner's listing) |
//! | `packs/<name>?version=<n>`, `packs/<name>/lib.mjs?version=<n>` | `GET` | the site's alone: a pack of version `n` as the page loads it, and its library as the page's module ([`super::packs`]) |
//! | `bot/pages`, `bot/pages/<registration>/serve`, `bot/runs`, `bot/runs/<run>`, `bot/runs/<run>/cancel` | `POST` (`GET` for a run) | the `bot` capability's routes ([`super::bot_pages`]), which the site API alone serves: no `/api` route is their twin. On every Clax whose runs bind packs (`Bot::packs`), a daemon's and a Worker's |
//!
//! Anything else under `/_clax/api/` is 404: comments and threads are the
//! review UI's, served on the public host alone.
//!
//! - **Who calls** is who the site's access check found
//!   ([`clax_http::site_access::SiteCaller`]), and no one else: the request's
//!   own `Authorization` is refused (401 `unauthorized`), its cookies and
//!   every `x-clax-…` header are dropped (so a page forges no tool call or
//!   git context into the audit), and the route sees the holder's identity as
//!   the public host would for their browser (the owner's with the token,
//!   as the owner's shell; a person's with their rights; a guest's; a link
//!   viewer's or a visitor's, which is no one's). Its `db` level is
//!   [`clax_http::db_caller::site_caller`]'s; every write is a page's.
//! - **Origin:** a request whose `Origin` is not the site's own is 403
//!   `forbidden_origin`, and a write (any method but `GET` and `HEAD`)
//!   without one is too. No answer carries `Access-Control-Allow-Origin`.
//! - **What a page is told it declares:** every caller's `artifact` read
//!   carries the declaration in force as `capabilities`
//!   ([`clax_store::Store::capabilities_in_force`]), so a page decides
//!   `use()` on what its owner approved, never on what waits.
//! - **A visitor** (a site open to the world) reads only `artifact`'s
//!   `{artifact: {id, title, current_version, capabilities}}`. On a hosted daemon each
//!   write of a visitor, a link viewer or a guest is counted per client
//!   address and per artifact ([`clax_http::hosted::Hosted::site_write`],
//!   429 `rate_limited`). Closing the site to the world refuses a visitor
//!   on their next request (`site_access_layer`) and closes their room
//!   socket (`super::room`, on `Event::SiteAccess`); a holder's room socket
//!   closes once they no longer read the artifact (a share removed, the
//!   link turned off, the person removed, the browser signed out: on
//!   `Event::Access`), and on the Worker it is checked again when it wakes.
//! - **Docs reads are validated** ([`docs_tag`]): a `GET docs/<path>` or
//!   `GET docs` answer (200, or 404 for a document that is not there)
//!   carries a weak `ETag` of the artifact's document sequence, its
//!   declaration and the caller; the same `If-None-Match` answers 304
//!   without reading, so a page polling for changes costs a lookup.
//! - **A page's upload** meets the contract's rules on the server
//!   ([`clax_core::publish::check_page_asset`]), whatever the page checked.

use super::{artifacts, assets, docs, room};
use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request};
use axum::handler::Handler;
use axum::http::{HeaderValue, Method, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use clax_core::ArtifactId;
use clax_core::rights::RightType;
use clax_http::agent;
use clax_http::error::ApiError;
use clax_http::host::SiteRequest;
use clax_http::hosted::{HostedRequest, MemberRights};
use clax_http::site_access::SiteCaller;
use clax_http::state::AppState;
use clax_store::hosted::SessionViewer;
use clax_store::site_sessions::Holder;
use serde_json::{Value, json};

/// Where the site API is mounted on a site host.
pub const PREFIX: &str = "/_clax/api/";

/// Whether a request on the site API never passes header `name` on: its
/// cookies, and every Clax header (`x-clax-…`: a session, a channel, a
/// tool call, a git context), which would make it speak for someone else
/// or forge what its audit records.
fn dropped(name: &str) -> bool {
    name.eq_ignore_ascii_case("cookie") || name.to_ascii_lowercase().starts_with("x-clax-")
}

/// The public host's routes the site API reaches, each at its
/// `/api/artifacts/{aid}/…` path and with its body limit there
/// (`crate::router`).
fn inner(state: &AppState) -> axum::Router {
    let r = Router::new()
        .route("/api/artifacts/{aid}", get(artifacts::get))
        .route("/api/artifacts/{aid}/docs", get(docs::list))
        .route(
            "/api/artifacts/{aid}/docs/{*path}",
            get(docs::get)
                .put(docs::put.layer(DefaultBodyLimit::max(
                    <agent::DocsPut as agent::Need>::LIMIT,
                )))
                .patch(docs::patch)
                .delete(docs::delete),
        )
        .route(
            "/api/artifacts/{aid}/docs:batch",
            post(docs::batch.layer(DefaultBodyLimit::max(clax_http::limits::DOCS_BATCH_LIMIT))),
        )
        .route(
            "/api/artifacts/{aid}/docs:str_replace",
            post(docs::str_replace),
        )
        .route("/api/artifacts/{aid}/docs:acquire", post(docs::acquire))
        // The site's own: the public host's `docs:collections` is the
        // owner's listing, which ignores the read rules.
        .route(
            "/api/artifacts/{aid}/docs:collections",
            get(docs::readable_collections),
        )
        .route(
            "/api/artifacts/{aid}/assets",
            get(assets::list).post(
                assets::upload.layer(DefaultBodyLimit::max(clax_http::limits::UPLOAD_BODY_LIMIT)),
            ),
        )
        .route(
            "/api/artifacts/{aid}/assets/{asset_id}",
            axum::routing::delete(assets::delete),
        );
    #[cfg(not(target_arch = "wasm32"))]
    let r = r.route("/api/artifacts/{aid}/room", get(room::room));
    // The `bot` capability's routes, mounted here and nowhere else.
    let r = {
        use super::bot_pages;
        let serve_limit = state.bot_pages.limits().request_bytes;
        r.route("/api/artifacts/{aid}/bot/pages", post(bot_pages::register))
            .route(
                "/api/artifacts/{aid}/bot/pages/{registration}/serve",
                post(bot_pages::serve.layer(DefaultBodyLimit::max(serve_limit))),
            )
            .route("/api/artifacts/{aid}/bot/runs", post(bot_pages::start))
            .route("/api/artifacts/{aid}/bot/runs/{run}", get(bot_pages::get))
            .route(
                "/api/artifacts/{aid}/bot/runs/{run}/cancel",
                post(bot_pages::cancel),
            )
    };
    #[cfg(target_arch = "wasm32")]
    let r = r.route("/api/artifacts/{aid}/room", get(room::room_socket));
    r.fallback(|| async { ApiError::not_found() })
        .with_state(state.clone())
}

/// `/_clax/api/…` for the site routes (`super::site`), under the site's
/// access check. Nested as a service, so the public host's routes see
/// their own path parameters alone.
pub fn routes(state: &AppState) -> Router<AppState> {
    let api = inner(state);
    let s = state.clone();
    Router::new().nest_service(
        "/_clax/api",
        tower::service_fn(move |req: Request| {
            let (s, api) = (s.clone(), api.clone());
            async move { Ok::<_, std::convert::Infallible>(dispatch(s, api, req).await) }
        }),
    )
}

/// The public host's path of site API path `rest` on artifact `aid`, when
/// the site API serves it.
fn inner_path(aid: &ArtifactId, rest: &str) -> Option<String> {
    let base = format!("/api/artifacts/{}", aid.as_str());
    match rest {
        "artifact" => Some(base),
        "docs" | "docs:batch" | "docs:acquire" | "docs:str_replace" | "docs:collections"
        | "assets" | "room" => Some(format!("{base}/{rest}")),
        r if r.starts_with("docs/") => Some(format!("{base}/{r}")),
        // The `bot` capability's routes: each segment one of an ID's
        // characters, so no path leaves the artifact's own.
        r if r.strip_prefix("bot/").is_some_and(|tail| {
            !tail.is_empty()
                && tail.split('/').all(|seg| {
                    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
        }) =>
        {
            Some(format!("{base}/{r}"))
        }
        // One segment: the asset's ID, which the route checks is this
        // artifact's.
        r if r
            .strip_prefix("assets/")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())) =>
        {
            Some(format!("{base}/{r}"))
        }
        _ => None,
    }
}

/// A cross-app read's source and the docs path of it, when site API path
/// `rest` is one (`read/<source>/docs`, `read/<source>/docs/<path>`).
fn read_target(rest: &str) -> Option<(ArtifactId, &str)> {
    let (source, tail) = rest.strip_prefix("read/")?.split_once('/')?;
    let source = ArtifactId::parse(source).ok()?;
    (tail == "docs" || tail.starts_with("docs/")).then_some((source, tail))
}

/// Whether `caller`, on artifact `reader`'s site, may read `source`'s
/// documents for it (`db.artifact(<source>)` in a page): a person or the
/// owner who may read `source` now ([`clax_http::site_access::holder_reads`]);
/// never a visitor, a link viewer or a guest, whose session names no one
/// with a right to another artifact. What `reader` may read of `source`
/// then is the read route's, as for any `X-Clax-Reader` request
/// ([`clax_http::db_caller::reader_caller`]: `reader` declares `source` in
/// `db.read`, and `source` shares to it or the owner granted it; at
/// `view`, with no viewer).
async fn read_source(
    s: &AppState,
    caller: &SiteCaller,
    reader: &ArtifactId,
    source: &ArtifactId,
) -> Result<bool, ApiError> {
    let holder = match caller {
        SiteCaller::Holder(h @ (Holder::Owner | Holder::Person(_))) => h.clone(),
        _ => return Ok(false),
    };
    if reader == source {
        return Ok(false);
    }
    let (source, hosted) = (source.clone(), s.hosted.is_some());
    s.store_call(move |st| clax_http::site_access::holder_reads(st, hosted, &holder, &source))
        .await
}

/// 403 `forbidden_origin`: a site API request from another origin.
fn forbidden_origin(site: &SiteRequest) -> ApiError {
    ApiError::forbidden(
        "forbidden_origin",
        format!(
            "this site's API answers its own pages alone: send Origin {}",
            site.origin
        ),
    )
}

/// The origin check (see the module docs).
fn origin_ok(req: &Request, site: &SiteRequest) -> bool {
    let write = !matches!(*req.method(), Method::GET | Method::HEAD);
    match req.headers().get(header::ORIGIN).map(|o| o.to_str()) {
        Some(Ok(o)) => o == site.origin,
        Some(Err(_)) => false,
        None => !write && !clax_http::viewer::fetched_from_elsewhere(req.headers()),
    }
}

async fn dispatch(s: AppState, api: axum::Router, req: Request) -> Response {
    match answer(s, api, req).await {
        Ok(r) | Err(r) => r,
    }
}

async fn answer(s: AppState, api: axum::Router, mut req: Request) -> Result<Response, Response> {
    let refuse = |e: ApiError| e.into_response();
    let (Some(site), Some(caller)) = (
        req.extensions().get::<SiteRequest>().cloned(),
        req.extensions().get::<SiteCaller>().cloned(),
    ) else {
        return Err(refuse(ApiError::not_found()));
    };
    if !origin_ok(&req, &site) {
        return Err(refuse(forbidden_origin(&site)));
    }
    if req.headers().contains_key(header::AUTHORIZATION) {
        return Err(refuse(ApiError::unauthorized()));
    }
    // Nested under `/_clax/api`, the path is what follows it.
    let rest = req
        .uri()
        .path()
        .strip_prefix('/')
        .unwrap_or_default()
        .to_string();
    let get = matches!(*req.method(), Method::GET | Method::HEAD);
    let head = *req.method() == Method::HEAD;
    if rest == "whoami" {
        if !get {
            return Err(refuse(method_not_allowed()));
        }
        return whoami(&s, &site.artifact, &caller).await.map_err(refuse);
    }
    if rest == "analytics" {
        if *req.method() != Method::POST {
            return Err(refuse(ApiError::new(
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "this route takes POST",
            )));
        }
        return page_view(&s, &site, req).await.map_err(refuse);
    }
    if let Some(pack) = rest.strip_prefix("packs/") {
        return super::packs::answer(&s, &site.artifact, pack, req.uri().query(), get)
            .await
            .map_err(refuse);
    }
    // A cross-app read: another artifact's documents, read for this one.
    let reading = read_target(&rest);
    let path = match &reading {
        Some((source, tail)) => {
            if !get {
                return Err(refuse(method_not_allowed()));
            }
            if !read_source(&s, &caller, &site.artifact, source)
                .await
                .map_err(refuse)?
            {
                return Err(refuse(ApiError::from(clax_http::db_caller::not_granted(
                    &site.artifact,
                    source,
                ))));
            }
            format!("/api/artifacts/{}/{tail}", source.as_str())
        }
        None => match inner_path(&site.artifact, &rest) {
            Some(p) => p,
            None => return Err(refuse(ApiError::not_found())),
        },
    };
    let visitor = matches!(caller, SiteCaller::Visitor(_));
    if visitor && rest == "artifact" {
        if !get {
            return Err(refuse(method_not_allowed()));
        }
        return visitor_artifact(&s, &site.artifact).await.map_err(refuse);
    }
    // Who signed in as no one (a visitor, a link viewer, a guest) is
    // counted: their writes are anyone's.
    let anyone = matches!(
        caller,
        SiteCaller::Visitor(_) | SiteCaller::Holder(Holder::Link | Holder::Guest(_))
    );
    if anyone
        && !get
        && let Some(h) = &s.hosted
    {
        h.site_write(req.headers(), req.extensions(), site.artifact.as_str())
            .map_err(refuse)?;
    }
    // A docs read's validator, read before the read itself, so it is never
    // newer than what it is sent with.
    let tag = if get && reading.is_none() && (rest == "docs" || rest.starts_with("docs/")) {
        docs_tag(&s, &site.artifact, &caller).await
    } else {
        None
    };
    if let Some(t) = &tag
        && if_none_match(req.headers(), t)
    {
        let mut res = axum::http::StatusCode::NOT_MODIFIED.into_response();
        let h = res.headers_mut();
        if let Ok(v) = HeaderValue::from_str(t) {
            h.insert(header::ETAG, v);
        }
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(res);
    }
    let hosted = holder_request(&s, &caller).await.map_err(refuse)?;
    let headers = req.headers_mut();
    let gone: Vec<_> = headers
        .keys()
        .filter(|n| dropped(n.as_str()))
        .cloned()
        .collect();
    for name in gone {
        headers.remove(name);
    }
    headers.insert(
        clax_http::headers::VIA_HEADER,
        HeaderValue::from_static("page"),
    );
    if reading.is_some()
        && let Ok(v) = HeaderValue::from_str(site.artifact.as_str())
    {
        headers.insert(clax_http::db_caller::READER_HEADER, v);
    }
    // The owner's site acts as the owner's shell does: with the token.
    if matches!(caller, SiteCaller::Holder(Holder::Owner)) {
        let bearer = HeaderValue::from_str(&format!("Bearer {}", s.token))
            .map_err(|_| refuse(ApiError::not_found()))?;
        headers.insert(header::AUTHORIZATION, bearer);
    }
    let ext = req.extensions_mut();
    ext.remove::<clax_http::extension::ViaExtension>();
    ext.remove::<agent::VerifiedGrant>();
    ext.insert(hosted);
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    *req.uri_mut() = format!("{path}{query}")
        .parse()
        .map_err(|_| refuse(ApiError::not_found()))?;
    use tower::ServiceExt as _;
    let Ok(mut res) = api.oneshot(req).await;
    if get && rest == "artifact" && res.status() == axum::http::StatusCode::OK {
        res = if head {
            without_body_validators(res)
        } else {
            in_force_as_declared(res).await.map_err(refuse)?
        };
    }
    res.headers_mut()
        .remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    // A document that is not there is as cacheable as one that is.
    let answered = matches!(res.status().as_u16(), 200 | 404);
    if let Some(t) = tag
        && answered
        && let Ok(v) = HeaderValue::from_str(&t)
    {
        res.headers_mut().insert(header::ETAG, v);
    }
    Ok(res)
}

/// `analytics`: a page view of the site's artifact, as its bridge reports
/// it (`web/bridge/src/count.ts`), whoever the site's access check let in;
/// who they are is never recorded. The artifact is the site host's, never
/// the body's. A body past [`clax_http::analytics::MAX_BODY`] is 413, one
/// that is not a report 400 `invalid_argument`; anything else is 204 with
/// no body, counted or not, so a page learns nothing of the rules. Nothing
/// is counted on a local Clax or in the Clax app, for a live page's
/// snapshot, with `Sec-GPC: 1`, from a User-Agent that is empty or names a
/// bot ([`clax_core::analytics::is_bot`]), from a client over its
/// [`clax_http::hosted::Attempt::PageView`] rate, or for a report
/// [`clax_http::analytics::view_of`] or
/// [`clax_http::analytics::Analytics::count`] does not count (a draft, a
/// deleted artifact, one whose analytics setting is off, a version past
/// its current one).
async fn page_view(s: &AppState, site: &SiteRequest, req: Request) -> Result<Response, ApiError> {
    use clax_http::analytics::{Context, host_of, read_report, sends_gpc, view_of};
    let (parts, body) = req.into_parts();
    let report = read_report(&parts.headers, body).await?;
    let done = || axum::http::StatusCode::NO_CONTENT.into_response();
    let Some(h) = &s.hosted else {
        return Ok(done());
    };
    let headers = &parts.headers;
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if s.embed.is_some()
        || s.live_ids.contains(site.artifact.as_str())
        || sends_gpc(headers)
        || clax_core::analytics::is_bot(ua)
    {
        return Ok(done());
    }
    let Some(client) = h.page_view(headers, &parts.extensions) else {
        return Ok(done());
    };
    let own: Vec<String> = [host_of(&site.origin), host_of(&h.origin)]
        .into_iter()
        .flatten()
        .collect();
    let own: Vec<&str> = own.iter().map(String::as_str).collect();
    let cx = Context {
        user_agent: ua,
        ch_mobile: headers
            .get("sec-ch-ua-mobile")
            .and_then(|v| v.to_str().ok()),
        country: h.country(headers),
        own_hosts: &own,
        site_domain: Some(s.sites().domain()),
    };
    let Some(view) = view_of(&report, &cx) else {
        return Ok(done());
    };
    let (analytics, aid, ua) = (s.analytics.clone(), site.artifact.clone(), ua.to_string());
    if let Err(e) = s
        .store_call(move |st| analytics.count(st, &aid, client, &ua, view))
        .await
    {
        tracing::warn!(code = e.code, "counting a page view failed");
    }
    Ok(done())
}

/// The validator of a docs read on `aid` by `caller` (`GET docs/<path>`,
/// `GET docs`): a weak `ETag` of the artifact's document sequence, which
/// every change to its documents advances (and so does a commit to its
/// kept state, so the tag can change with no document changed), with the
/// artifact's declaration
/// and the caller's level and viewer, which decide what a read finds at one
/// sequence. `None` when either could not be read: the read goes unvalidated.
async fn docs_tag(s: &AppState, aid: &ArtifactId, caller: &SiteCaller) -> Option<String> {
    let seq = s
        .app_data_call(aid, clax_store::app_data::AppDataOp::Seq, |r| r?.into_seq())
        .await
        .ok()?;
    let (caller, aid, hosted) = (caller.clone(), aid.clone(), s.hosted.is_some());
    let who = s
        .store_call(move |st| {
            let c = clax_http::db_caller::site_caller_at(st, hosted, &caller, aid.as_str())?;
            let caps = st.doc_capabilities(&aid)?;
            Ok(format!(
                "{}\n{}\n{caps}",
                c.level.as_str(),
                c.viewer.unwrap_or_default()
            ))
        })
        .await
        .ok()?;
    let h = clax_core::secret::sha256_hex(&who);
    Some(format!("W/\"{seq}-{}\"", &h[..16]))
}

/// Whether `headers`' `If-None-Match` names `tag` (or is `*`).
fn if_none_match(headers: &axum::http::HeaderMap, tag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|t| t == tag || t == "*")
}

fn method_not_allowed() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "this route takes GET",
    )
}

/// The identity a site caller's request carries to the public host's
/// routes: the holder's browser session as the hosted gate would find it
/// (with a person's scope, and on a hosted daemon the owner's), its
/// `Origin` checked; a link viewer and a visitor have none.
async fn holder_request(s: &AppState, caller: &SiteCaller) -> Result<HostedRequest, ApiError> {
    let (caller, hosted) = (caller.clone(), s.hosted.is_some());
    s.store_call(move |st| site_hosted_request(st, hosted, &caller))
        .await
}

/// [`holder_request`], read from the store: what a site socket's host
/// rebuilds its caller's identity with when it reopens the socket.
///
/// # Errors
/// The store's.
pub(crate) fn site_hosted_request(
    st: &clax_store::Store,
    hosted: bool,
    caller: &SiteCaller,
) -> clax_core::Result<HostedRequest> {
    let (session, member) = match caller {
        // On a hosted daemon the owner is held to their reach, as the gate
        // holds the owner's browser.
        SiteCaller::Holder(Holder::Owner) => (
            Some(SessionViewer {
                viewer: st.owner_viewer(true)?,
                owner: true,
                guest: false,
            }),
            if hosted {
                Some(MemberRights::owner(st)?)
            } else {
                None
            },
        ),
        SiteCaller::Holder(Holder::Person(pid)) => match st.viewer_by_public_id(pid)? {
            Some(viewer) => (
                Some(SessionViewer {
                    viewer,
                    owner: false,
                    guest: false,
                }),
                Some(MemberRights::of_person(st, pid)?),
            ),
            None => (None, None),
        },
        SiteCaller::Holder(Holder::Guest(pid)) => (
            st.viewer_by_public_id(pid)?.map(|viewer| SessionViewer {
                viewer,
                owner: false,
                guest: true,
            }),
            None,
        ),
        SiteCaller::Holder(Holder::Link) | SiteCaller::Visitor(_) => (None, None),
    };
    Ok(HostedRequest {
        session,
        origin_checked: true,
        member,
        cookie_sha256: None,
    })
}

/// `whoami`: who the site's caller is, computed by the server.
///
/// `{kind, id?, name?, level, can_edit}`: `kind` is `owner`, `person`,
/// `guest`, `link` (a link viewer) or `visitor` (a site open to the world);
/// `id` the viewer's public ID, or a visitor's visitor ID (a link viewer has
/// none); `name` the viewer's display name, when they have one; `level` the
/// caller's `db` level (`public` for a guest, a link viewer and a visitor);
/// `can_edit` whether they may publish the artifact's versions (the owner,
/// on a hosted daemon at an artifact the owner made or one shared with them
/// to edit, and a person whose rights `update` it); `answers_for` whether
/// they answer for the clax, as its page's `bot` capability is served to
/// them (`crate::bot::pages::answers_for`: on a person's own Clax the
/// owner, on a hosted one the page's maker), which the bridge offers
/// `bot` by.
async fn whoami(s: &AppState, aid: &ArtifactId, caller: &SiteCaller) -> Result<Response, ApiError> {
    let (caller, aid, hosted) = (caller.clone(), aid.clone(), s.hosted.is_some());
    let v = s
        .store_call(move |st| {
            let level =
                clax_http::db_caller::site_caller_at(st, hosted, &caller, aid.as_str())?.level;
            let viewer = |pid: &str| -> clax_core::Result<Option<String>> {
                Ok(st.viewer_by_public_id(pid)?.and_then(|v| v.display_name))
            };
            let (kind, id, name, can_edit) = match &caller {
                SiteCaller::Holder(Holder::Owner) => {
                    let v = st.owner_viewer(true)?;
                    let edits = !hosted
                        || MemberRights::owner(st)?.allows_at(
                            st,
                            (RightType::Artifacts, "update"),
                            aid.as_str(),
                        )?;
                    ("owner", Some(v.public_id), v.display_name, edits)
                }
                SiteCaller::Holder(Holder::Person(pid)) => {
                    let m = MemberRights::of_person(st, pid)?;
                    let edits = m.allows_at(st, (RightType::Artifacts, "update"), aid.as_str())?;
                    ("person", Some(pid.clone()), viewer(pid)?, edits)
                }
                SiteCaller::Holder(Holder::Guest(pid)) => {
                    ("guest", Some(pid.clone()), viewer(pid)?, false)
                }
                SiteCaller::Holder(Holder::Link) => ("link", None, None, false),
                SiteCaller::Visitor(vid) => ("visitor", Some(vid.clone()), None, false),
            };
            let person = match &caller {
                SiteCaller::Holder(Holder::Owner) => Some(clax_store::roles::OWNER),
                SiteCaller::Holder(Holder::Person(pid)) => Some(pid.as_str()),
                _ => None,
            };
            let answers_for = match person {
                Some(p) => crate::bot::pages::answers_for(st, hosted, p, aid.as_str())?,
                None => false,
            };
            let mut v = json!({
                "kind": kind,
                "level": level.as_str(),
                "can_edit": can_edit,
                "answers_for": answers_for,
            });
            if let Some(id) = id {
                v["id"] = json!(id);
            }
            if let Some(name) = name {
                v["name"] = json!(name);
            }
            Ok(v)
        })
        .await?;
    Ok(no_store(Json(v).into_response()))
}

/// `res`, a site holder's answer to `GET /api/artifacts/<id>`, with
/// `artifact.capabilities` the declaration in force (its
/// `artifact.capabilities_in_force`; null where the view withholds the
/// declaration, and where the field is missing), which the page's bridge
/// decides `use()` from. Its `ETag` and `Content-Length` go with the body
/// they described.
///
/// # Errors
/// 500 `internal` when the answer is not the JSON it should be: nothing is
/// passed on that could carry the full declaration.
async fn in_force_as_declared(res: Response) -> Result<Response, ApiError> {
    let (mut parts, body) = res.into_parts();
    let broken = || {
        ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the artifact read could not be narrowed to its declaration in force",
        )
    };
    let bytes = axum::body::to_bytes(body, 16 << 20)
        .await
        .map_err(|_| broken())?;
    let mut v: Value = serde_json::from_slice(&bytes).map_err(|_| broken())?;
    let Some(a) = v.get_mut("artifact").and_then(Value::as_object_mut) else {
        return Err(broken());
    };
    let in_force = a
        .get("capabilities_in_force")
        .cloned()
        .unwrap_or(Value::Null);
    a.insert("capabilities".into(), in_force);
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::ETAG);
    Ok(Response::from_parts(parts, Body::from(v.to_string())))
}

/// `res`, a site holder's answer to `HEAD /api/artifacts/<id>`, which has
/// no body to narrow: its `ETag` and `Content-Length` described the full
/// declaration's body, which the narrowed `GET` does not send, so they go.
fn without_body_validators(res: Response) -> Response {
    let (mut parts, body) = res.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::ETAG);
    Response::from_parts(parts, body)
}

/// `artifact` for a visitor: `{artifact: {id, title, current_version,
/// capabilities}}`, what a page reads of itself (`capabilities` its
/// declaration in force, [`clax_store::Store::capabilities_in_force`], from
/// which the bridge decides what `use()` resolves), and nothing of who
/// works on it.
async fn visitor_artifact(s: &AppState, aid: &ArtifactId) -> Result<Response, ApiError> {
    let aid = aid.clone();
    let v: Value = s
        .store_call(move |st| {
            let a = st
                .get_artifact(&aid)?
                .ok_or(clax_core::CoreError::NotFound)?;
            Ok(json!({"artifact": {
                "id": a.id.as_str(),
                "title": a.title,
                "current_version": a.current_version,
                "capabilities": st.capabilities_in_force(&aid)?,
            }}))
        })
        .await?;
    Ok(no_store(Json(v).into_response()))
}

fn no_store(mut res: Response<Body>) -> Response<Body> {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn every_path_is_the_hosts_artifacts() {
        let a = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        for (rest, want) in [
            ("artifact", Some("/api/artifacts/7q3k9mzx2b4t")),
            ("docs", Some("/api/artifacts/7q3k9mzx2b4t/docs")),
            ("docs/a/b", Some("/api/artifacts/7q3k9mzx2b4t/docs/a/b")),
            ("docs:batch", Some("/api/artifacts/7q3k9mzx2b4t/docs:batch")),
            ("assets", Some("/api/artifacts/7q3k9mzx2b4t/assets")),
            (
                "assets/01J0000000000000000000000A",
                Some("/api/artifacts/7q3k9mzx2b4t/assets/01J0000000000000000000000A"),
            ),
            ("assets/", None),
            ("assets/a/b", None),
            ("assets/..", None),
            ("room", Some("/api/artifacts/7q3k9mzx2b4t/room")),
            ("threads", None),
            ("artifact/8q3k9mzx2b4t", None),
            ("bot/pages", Some("/api/artifacts/7q3k9mzx2b4t/bot/pages")),
            (
                "bot/runs/01J0000000000000000000000A/cancel",
                Some("/api/artifacts/7q3k9mzx2b4t/bot/runs/01J0000000000000000000000A/cancel"),
            ),
            ("bot/", None),
            ("bot/../docs", None),
            ("bot//runs", None),
            ("../artifacts/8q3k9mzx2b4t", None),
            ("", None),
        ] {
            assert_eq!(inner_path(&a, rest).as_deref(), want, "{rest}");
        }
    }
}
