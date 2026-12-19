//! A Cloudflare Worker that runs the Clax server: one Durable Object per
//! Clax instance ([`instance::InstanceDo`]), one per artifact serving its
//! site and keeping its documents ([`clax::ClaxArtifactDo`],
//! [`app_docs`]), one per artifact keeping its access record
//! ([`shell::ClaxShellDo`]), one per artifact where its documents were kept
//! before ([`app_data::AppDataDo`], bound until every clax's moved), the
//! web UI from Workers Static Assets,
//! and, beside them, the SQLite-on-Durable-Object spike ([`ClaxDb`]) the
//! VFS was proved with.
//!
//! # The Worker
//!
//! Every request goes to the Worker first (`run_worker_first`), which
//! classifies it by its host before its path (`route`):
//!
//! - `/_internal/` on any host, and any request naming an internal host
//!   ([`INSTANCE_INTERNAL`], `app_data::APP_DATA_INTERNAL`,
//!   `clax::CLAX_INTERNAL`, `shell::CLAX_SHELL_INTERNAL`), is 404 (see
//!   Pushes), as is any request whose `Host` names a port that is no number;
//! - a site host, `<artifact ID>.<SITE_DOMAIN>` (`<artifact ID>.localhost`
//!   without `SITE_DOMAIN` or `HOSTED`; `instance::site_hosts`), is that
//!   artifact's site: the site routes (`clax_server::routes::site`) in the
//!   artifact's own object answer every path there
//!   ([`clax::ClaxArtifactDo`], named by its ID, never the instance's),
//!   the UI's files under `/_clax/` from the static assets as the site
//!   routes serve them, with the headers the site layer gives every site
//!   response (`site_access::site_headers`)
//!   and no `Access-Control-Allow-Origin`. A page view's report there
//!   (`POST /_clax/api/analytics`) goes to that object with
//!   `CF-IPCountry` set from `request.cf.country`, replacing the client's
//!   ([`with_country`]). No site request reaches the instance's object but
//!   the few its artifact's object hands it (an asset uploaded or deleted,
//!   a draft's file, the page runtime's read of its artifact, and its copy
//!   when it holds none:
//!   `clax::ClaxArtifactDo`'s Calls to the instance). Each request the
//!   Worker sends a clax's object says whether every artifact has its copy
//!   (`SyncComplete`);
//!   No path-first route below is reached on a site host: `/git/`, `/_diag/`, `/_dev/repos/` and `/do/` are the
//!   site's own paths, as `/mcp` and `/api/` are;
//! - with `CLAX_TEST_ROUTES` = `1` (`0` in `wrangler.jsonc`), `/do/{name}/…`
//!   goes to the spike object named `name` (below), whose routes check no
//!   credential; otherwise `/do/` is a path like any other, the instance's;
//! - on the app host, `/`, `/inbox`, `/people`, `/tags`, `/admin`,
//!   `/settings`, `/me` and `/audit` are the shell's
//!   `index.html`, from the static assets, with the headers the daemon's
//!   `shell::gallery_page` sends (no framing, revalidated) and no
//!   first-load data (its marker an inert comment: the shell fetches it),
//!   except on a hosted instance (`HOSTED` = `1`), whose gate decides who
//!   gets them and whose instance serves them as the daemon does, with
//!   each viewer's first-load data (`clax_server::shell::gallery`);
//! - `/_clax/<path>` is the web UI's file from the static assets with the
//!   daemon's caching (`shell::asset_cache`), and for the embeddable
//!   overlay's files its type and any-origin reads (`shell::embed_file`),
//!   except the bridge and the contract's type definitions, which the
//!   server answers;
//! - an artifact's room on the app host (`/api/artifacts/<ID>/room`, a
//!   well-formed ID) goes to its own object too, which holds its one room
//!   hub, the site's sockets (`/_clax/api/room`) and the app host's alike
//!   (`clax`'s App host room);
//! - everything else (the API, `/a/…` with its first-load data, the
//!   stream's WebSocket) goes to the instance's object, named by
//!   `CLAX_INSTANCE` (`default` when unset). A file the assets lack goes
//!   there too.
//!
//! A `SITE_DOMAIN` hosted mode refuses (`instance::site_hosts`: not a bare
//! domain, or `PUBLIC_ORIGIN`'s host, above it or under it) makes every
//! request 500, naming the var. Browsers send `*.localhost` to this
//! machine, so under `wrangler dev` the site hosts work with `SITE_DOMAIN`
//! = `localhost`; a deploy routes `*.<SITE_DOMAIN>/*` to the Worker
//! (`README.md` has the DNS).
//!
//! `RETIRED_CONTENT_ORIGIN`, when set, is the host that served every
//! artifact's content at keyed addresses before sites: its requests go to
//! the instance whatever their path ([`Route::Retired`]), which answers an
//! asset's old address with a 301 to its artifact's site and nothing else
//! (`clax_http::hosted::Hosted::with_retired_content_origin`).
//!
//! # The spike's routes
//!
//! Only with `CLAX_TEST_ROUTES` = `1`, which `test-wasm.mjs` sets:
//!
//! - `POST /do/{name}/init`: creates the `notes` and `blobs` tables;
//! - `POST /do/{name}/notes?body=…`: inserts a note;
//! - `GET /do/{name}/notes`: lists the notes;
//! - `POST /do/{name}/abort?body=…`: inserts a note and rolls it back;
//! - `POST /do/{name}/fill?mb=…`: inserts `mb` MiB of random 64 KiB blobs in
//!   one transaction;
//! - `GET /do/{name}/stats?check=1`: page counts, store counters and,
//!   with `check`, `PRAGMA integrity_check` and a digest of the blobs;
//! - `POST /do/{name}/journal?mode=…`: runs `PRAGMA journal_mode=…`, which
//!   the connection refuses for any mode but `MEMORY`;
//! - `GET /do/{name}/ws`: a WebSocket; each text message is stored as a note
//!   and answered with its row ID and the note count.
//!
//! The Worker also hands `/git/<repo>.git/…` and `/_dev/repos/…` to
//! [`repos`] (artifact repositories, their tokens and assets), and, with
//! `CLAX_DIAG_ROUTES` = `1`, `/_diag/…` to [`diag`] (what the platform's
//! bindings answer, for the owner's token only).
//!
//! # Pushes
//!
//! A commit pushed to an artifact's repository becomes a version when the
//! instance records it: `POST /_internal/pushed` on the instance's object,
//! at the host [`INSTANCE_INTERNAL`] (`{"artifact", "person",
//! "session"}`, the last two whom the push's token was handed to), which
//! only other objects and the Worker's own handlers reach: the Worker
//! answers any request for `/_internal/`, or naming that host, with 404
//! rather than forward it.
//! `RepoDO` makes the call once the stand-in takes a push; the Worker's
//! queue consumer makes it for each artifact a Cloudflare Artifacts
//! `cf.artifacts.repo.pushed` event names (`clax_git::events`), acking
//! the event's messages when it succeeds or is refused (4xx), and retrying
//! them otherwise, at most `max_retries` times (`wrangler.jsonc`). The
//! event, as `clax_git::events` reads it, names no pusher, and pushes to
//! Artifacts never pass `RepoDO`, so their commits are the owner's.
//! Before each publish the instance records any commits still unrecorded,
//! so a lost event never blocks one.
//!
//! Build and run from this directory: `npm install`, then `npm run dev`
//! (`wrangler dev --local --persist-to .wrangler/state`, which runs
//! `build.sh`; build the web UI first with `scripts/build-web.sh`); `npm
//! run size` prints the upload size. `cargo test` runs the VFS's tests
//! natively; `npm run test:wasm` (`test-wasm.mjs`) builds the Worker and
//! checks the spike's routes under `wrangler dev --local` across a restart,
//! and `npm run e2e` (`e2e.mjs`) the Clax instance in two browsers.

mod app_data;
mod app_docs;
pub mod bot;
mod clax;
pub mod diag;
mod instance;
mod log;
pub mod repos;
pub mod sandbox;
mod shell;
mod store;
mod web;
pub mod web_source;

use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Json;
use axum::extract::{Query, State as AxState};
use axum::http::{HeaderValue, StatusCode, header};
use axum::routing::{get, post};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tower_service::Service;
use worker::{
    DurableObject, Env, HttpRequest, HttpResponse, Request, Response, Result, State, WebSocket,
    WebSocketIncomingMessage, WebSocketPair, durable_object, event,
};

use clax_http::host::SiteHosts;

pub use crate::app_data::AppDataDo;
pub use crate::clax::ClaxArtifactDo;
pub use crate::instance::InstanceDo;
pub use crate::shell::ClaxShellDo;

/// The web UI's static assets (`assets.binding` in `wrangler.jsonc`); the
/// `ASSETS` name is the artifact assets' R2 bucket ([`repos::worker`]).
const WEB_BINDING: &str = "WEB";
use crate::store::DoPageStore;

/// The Worker (see the crate docs). It takes the runtime's `Request` as
/// it is, so a body it reads or forwards is the runtime's own stream (an
/// `HttpRequest`'s is re-wrapped in a stream this module serves, and
/// reading or cancelling that one throws past wasm-bindgen).
#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: worker::Context) -> Result<Response> {
    crate::log::init();
    // No client sets the Worker's own headers, on any route.
    let req = scrubbed(req)?;
    let path = req.path();
    let url_host = req.url()?.host_str().map(str::to_owned);
    let host = req.headers().get("host")?.unwrap_or_default();
    let sites = match instance::site_hosts(&env) {
        Ok(s) => s.unwrap_or_else(SiteHosts::local),
        Err(e) => return Response::error(format!("the instance could not start: {e}"), 500),
    };
    // The spike's routes write to its objects unauthenticated: tests only.
    let spike = env
        .var("CLAX_TEST_ROUTES")
        .is_ok_and(|v| v.to_string() == "1");
    let retired = env
        .var("RETIRED_CONTENT_ORIGIN")
        .ok()
        .and_then(|v| authority(&v.to_string()));
    let hosts = Hosts {
        sites: &sites,
        retired: retired.as_deref(),
    };
    match route(&path, url_host.as_deref(), &host, &hosts, spike) {
        Route::Refused => return Response::error("Not found", 404),
        Route::Retired => return to_instance(&env, req).await,
        #[cfg(target_arch = "wasm32")]
        Route::Diag => {
            if let Some(res) = diag::route(&env, &req).await {
                return res;
            }
        }
        #[cfg(target_arch = "wasm32")]
        Route::Git => return repos::worker::forward_git(&env, req).await,
        #[cfg(target_arch = "wasm32")]
        Route::DevRepos => return repos::worker::dev_route(&env, req).await,
        #[cfg(not(target_arch = "wasm32"))]
        Route::Diag | Route::Git | Route::DevRepos => {}
        Route::Spike(None) => {
            let headers = worker::Headers::new();
            headers.set("x-clax-error", "routes live under /do/{name}/")?;
            return Ok(Response::empty()?.with_status(404).with_headers(headers));
        }
        Route::Spike(Some(name)) => {
            let stub = env.durable_object("CLAX_DB")?.get_by_name(name)?;
            return stub.fetch_with_request(req).await;
        }
        Route::Site => {
            // The artifact's own object serves its site
            // (`clax::ClaxArtifactDo`), never the instance's.
            let (site, aid) = site_object(&env, &sites, &host)?;
            let aid = Some(&aid);
            // A service worker's script, of any path, is the server's
            // answer: Clax's own, which unregisters itself, or on a site
            // whose `content_security_policy` is `unrestricted` its own file
            // (`clax_http::host::site_layer`, which reads the setting).
            let worker_script = req
                .headers()
                .get("service-worker")?
                .is_some_and(|v| v.eq_ignore_ascii_case("script"));
            match site_first(&path, worker_script) {
                SiteFirst::PageView => {
                    let req = SyncComplete::told(&env, with_country(req)?, aid).await?;
                    return SyncComplete::heard(to_object(&env, Some(site), req).await?);
                }
                SiteFirst::Object => {
                    let req = SyncComplete::told(&env, req, aid).await?;
                    return SyncComplete::heard(to_object(&env, Some(site), req).await?);
                }
                SiteFirst::Files => {}
            }
            if let Some(mut res) = static_asset(&env, &path, false).await? {
                let hosted = env.var("HOSTED").is_ok_and(|v| v.to_string() == "1");
                let public = env
                    .var("PUBLIC_ORIGIN")
                    .ok()
                    .and_then(|v| clax_core::config::hosted_origin(&v.to_string()))
                    .filter(|_| hosted);
                site_static_headers(res.headers_mut(), public.as_deref(), &host);
                return Response::try_from(res);
            }
            let req = SyncComplete::told(&env, req, aid).await?;
            return SyncComplete::heard(to_object(&env, Some(site), req).await?);
        }
        Route::App => {}
    }
    // A browser's request of a clax's live side or reads that carries the
    // instance's ticket for its session, and no other credential: the
    // clax's shell object, never the instance's
    // (`clax::shell_route`, `clax_http::shell_gate`). Without a ticket the
    // instance answers it as before.
    if let Some(aid) = clax::shell_route(&req.method(), &path)
        && carries_ticket_alone(&req)?
        && (clax::thread_route(&req.method(), &path).is_none() || clax::threads_at_shell(&env))
    {
        let shell = env
            .durable_object(shell::CLAX_SHELL_BINDING)?
            .get_by_name(aid)?;
        let req = SyncComplete::told(&env, req, None).await?;
        return SyncComplete::heard(to_object(&env, Some(shell), req).await?);
    }
    // An artifact's room is one hub, in its own object: the app host's
    // socket goes there too.
    if let Some(aid) = app_room(&path) {
        let stub = env
            .durable_object(clax::CLAX_BINDING)?
            .get_by_name(aid.as_str())?;
        let req = SyncComplete::told(&env, req, None).await?;
        return SyncComplete::heard(to_object(&env, Some(stub), req).await?);
    }
    // A hosted instance's gate decides who gets the gallery pages (a
    // guest is sent to sign in), so the instance serves them there.
    let hosted = env.var("HOSTED").is_ok_and(|v| v.to_string() == "1");
    if let Some(res) = static_asset(&env, &path, !hosted).await? {
        return Response::try_from(res);
    }
    to_instance(&env, req).await
}

/// Whether `req` carries a ticket (`clax_http::shell_gate::TICKET_HEADER`,
/// or on a WebSocket opening its `TICKET_QUERY` parameter) and no
/// `Authorization` (an agent's or the owner's token, which the instance
/// alone takes).
fn carries_ticket_alone(req: &Request) -> Result<bool> {
    use clax_http::shell_gate::{TICKET_HEADER, TICKET_QUERY};
    if req.headers().has("authorization")? {
        return Ok(false);
    }
    if req.headers().has(TICKET_HEADER)? {
        return Ok(true);
    }
    let upgrade = req
        .headers()
        .get("upgrade")?
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    Ok(upgrade && req.url()?.query_pairs().any(|(k, _)| k == TICKET_QUERY))
}

/// A page view's report on a site host (`POST /_clax/api/analytics`,
/// `clax_server::routes::site_api`).
const PAGE_VIEW_PATH: &str = "/_clax/api/analytics";

/// Where a site host's request goes before the static files are looked in.
#[derive(Debug, PartialEq, Eq)]
enum SiteFirst {
    /// A page view's report: to the object serving the site with
    /// Cloudflare's country ([`with_country`]).
    PageView,
    /// A service worker's script: to the object serving the site as it
    /// came.
    Object,
    /// The static files, then the object serving the site.
    Files,
}

/// Where a site host's request for `path` goes first, `worker_script` when
/// it carries `Service-Worker: script`. A page view's report goes with
/// Cloudflare's country whatever else it carries: anyone may send a
/// `Service-Worker` header, and a report sent with one must not take the
/// client's own `CF-IPCountry` to the object serving the site.
fn site_first(path: &str, worker_script: bool) -> SiteFirst {
    if path == PAGE_VIEW_PATH {
        SiteFirst::PageView
    } else if worker_script {
        SiteFirst::Object
    } else {
        SiteFirst::Files
    }
}

/// The header a page view's country is forwarded in.
const COUNTRY_HEADER: &str = "cf-ipcountry";

/// `req`, a page view's report, with `CF-IPCountry` set to the country
/// Cloudflare places the client in (`request.cf.country`,
/// [`forwarded_country`]), replacing whatever the client sent, and removed
/// where Cloudflare names none: the object serving the site, whose request
/// has no `cf` of its own, takes the header as given
/// (`clax_http::hosted::Hosted::country`). The runtime's request cannot be
/// changed, so it is made anew over the same body.
fn with_country(req: Request) -> Result<Request> {
    let country = forwarded_country(req.cf().and_then(worker::Cf::country));
    reheaded(req, |h| match &country {
        Some(c) => h.set(COUNTRY_HEADER, c),
        None => h.delete(COUNTRY_HEADER),
    })
}

/// `req` made anew over the same body with its headers as `change` leaves
/// a copy of them: the runtime's request cannot be changed.
fn reheaded(req: Request, change: impl FnOnce(&worker::Headers) -> Result<()>) -> Result<Request> {
    let headers = req.headers().clone();
    change(&headers)?;
    let init = worker::web_sys::RequestInit::new();
    init.set_headers(headers.as_ref());
    let made = worker::web_sys::Request::new_with_request_and_init(req.inner(), &init)?;
    Ok(Request::from(made))
}

/// The headers the Worker, and the objects among themselves, set for one
/// another alone: no request a client sends carries any of them past the
/// Worker ([`scrubbed`]), on any route, to any object or the instance.
pub(crate) const PRIVATE_HEADERS: &[&str] = &[
    clax::OWNER_HEADER,
    clax::SYNC_COMPLETE_HEADER,
    clax_http::clax_visitors::TOLD_HEADER,
    clax::HANDED_PATH,
    clax::HANDED_ARTIFACT,
    clax::HANDED_HOST,
    clax::HANDED_CALLER,
];

/// Whether header `name` is one of [`PRIVATE_HEADERS`] (any letter case).
fn private_header(name: &str) -> bool {
    PRIVATE_HEADERS.iter().any(|h| h.eq_ignore_ascii_case(name))
}

/// `req` without any of [`PRIVATE_HEADERS`]: as it came when it carries
/// none, else made anew over the same body.
fn scrubbed(req: Request) -> Result<Request> {
    let carries = req.headers().keys().any(|k| private_header(&k));
    if !carries {
        return Ok(req);
    }
    reheaded(req, |h| {
        for name in PRIVATE_HEADERS {
            h.delete(name)?;
        }
        Ok(())
    })
}

/// Whether every artifact has its copy, as this isolate knows it: what
/// the Worker tells each clax's object it sends a request
/// (`clax::SYNC_COMPLETE_HEADER`), so an object that holds no copy then
/// answers as for an artifact that does not exist without asking the
/// instance (`clax`'s Before a copy). The Worker keeps no state but this
/// isolate's memory: it asks the instance once per isolate
/// (`GET /_internal/worker-facts`, at its first request to a clax's object;
/// again at a later request, [`FACTS_RETRY_MS`] or more after, when the
/// question failed; one question in flight at a time, which every request
/// meanwhile awaits), and learns it besides from any object's answer that
/// carries the header. Once known it stays known: the instance records when
/// a pass first sent every artifact and keeps it.
///
/// The same question gives the SHA-256 of the instance owner's token: a
/// request to a clax's object that presents that token (`Authorization:
/// Bearer`) goes with `clax::OWNER_HEADER` in its place, and the object
/// serves it as its own owner's, as the instance's site host served the
/// owner's token; the object never sees the token.
///
/// And, transitional (`clax_http::clax_visitors`), the instance's visitor
/// keys and the visitor cookie's name, kept in this isolate's memory alone
/// and never logged: a site request whose visitor cookie the instance's
/// keys minted goes with the visitor ID it stood for there in
/// `clax_http::clax_visitors::TOLD_HEADER`, and one the Worker could not
/// check, before it knows the keys, with that it could not.
struct SyncComplete;

/// The SHA-256 of the instance owner's token, as the instance answered
/// [`SyncComplete`]'s question.
static OWNER_TOKEN_SHA256: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The instance's visitor keys and the visitor cookie's name, as it
/// answered [`SyncComplete`]'s question: once known, the question is not
/// asked again.
static VISITOR_FACTS: std::sync::OnceLock<(clax_http::site_access::VisitorKeys, String)> =
    std::sync::OnceLock::new();

/// When [`SyncComplete`]'s question last failed, in milliseconds since the
/// epoch; 0 when it never did.
static FACTS_FAILED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long after a failed question the next request asks again.
const FACTS_RETRY_MS: u64 = 5_000;

/// Whether the question is to be asked at `now`, after one that failed at
/// `failed_at` (0: none failed), both in milliseconds since the epoch.
fn facts_due(failed_at: u64, now: u64) -> bool {
    failed_at == 0 || now >= failed_at.saturating_add(FACTS_RETRY_MS)
}

/// [`SyncComplete`]'s question in flight.
type Asking = futures_util::future::Shared<futures_util::future::LocalBoxFuture<'static, ()>>;

thread_local! {
    static ASKING: std::cell::RefCell<Option<Asking>> = const { std::cell::RefCell::new(None) };
}

/// [`SyncComplete`]'s state: not yet known complete, or complete.
static SYNC_COMPLETE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const SYNC_DONE: u8 = 2;

impl SyncComplete {
    /// Whether every artifact has its copy, asking the instance when this
    /// isolate has not learned its facts and no failed question is recent.
    async fn known(env: &Env) -> bool {
        let done = || SYNC_COMPLETE.load(Ordering::Relaxed) == SYNC_DONE;
        if VISITOR_FACTS.get().is_some() {
            return done();
        }
        let call = match ASKING.with(|a| a.borrow().clone()) {
            Some(c) => c,
            None => {
                let now = js_sys::Date::now() as u64;
                if !facts_due(FACTS_FAILED_AT.load(Ordering::Relaxed), now) {
                    return done();
                }
                let env = env.clone();
                let c: Asking = futures_util::FutureExt::shared(Box::pin(async move {
                    if let Err(e) = worker_facts(&env).await {
                        worker::console_warn!("the instance's facts were not read: {e}");
                        FACTS_FAILED_AT.store(js_sys::Date::now() as u64, Ordering::Relaxed);
                    }
                })
                    as futures_util::future::LocalBoxFuture<'static, ()>);
                ASKING.with(|a| *a.borrow_mut() = Some(c.clone()));
                c
            }
        };
        call.clone().await;
        ASKING.with(|a| {
            let mut a = a.borrow_mut();
            if a.as_ref().is_some_and(|c| c.ptr_eq(&call)) {
                *a = None;
            }
        });
        done()
    }

    /// `req`, for a clax's object, carrying the header when every artifact
    /// has its copy; on artifact `site`'s site host, the owner's token
    /// replaced by the owner's mark, and what the Worker found of its
    /// visitor cookie ([`visitor_told`]). [`scrubbed`] removed whatever of
    /// these the client sent.
    async fn told(
        env: &Env,
        req: Request,
        site: Option<&clax_core::ArtifactId>,
    ) -> Result<Request> {
        let done = Self::known(env).await;
        let visitor = match site {
            Some(aid) => visitor_told(req.headers(), aid)?,
            None => None,
        };
        reheaded(req, |h| {
            if done {
                h.set(clax::SYNC_COMPLETE_HEADER, "1")?;
            }
            let presented = h
                .get("authorization")?
                .and_then(|v| v.strip_prefix("Bearer ").map(str::to_string));
            let owner = OWNER_TOKEN_SHA256.get().is_some_and(|known| {
                presented.is_some_and(|t| {
                    clax_core::secret::constant_time_eq(
                        clax_core::secret::sha256_hex(t.trim()).as_bytes(),
                        known.as_bytes(),
                    )
                })
            });
            if site.is_some() && owner {
                h.delete("authorization")?;
                h.set(clax::OWNER_HEADER, "1")?;
            }
            if let Some(t) = &visitor {
                h.set(clax_http::clax_visitors::TOLD_HEADER, t.header_value())?;
            }
            Ok(())
        })
    }

    /// `res`, a clax's object's answer, without the header; one that
    /// carried it tells this isolate that every artifact has its copy.
    fn heard(res: Response) -> Result<Response> {
        if res.status_code() == 101 || res.headers().get(clax::SYNC_COMPLETE_HEADER)?.is_none() {
            return Ok(res);
        }
        SYNC_COMPLETE.store(SYNC_DONE, Ordering::Relaxed);
        let headers = res.headers().clone();
        headers.delete(clax::SYNC_COMPLETE_HEADER)?;
        let status = res.status_code();
        let inner: worker::web_sys::Response = res.into();
        let init = worker::web_sys::ResponseInit::new();
        init.set_status(status);
        init.set_status_text(&inner.status_text());
        init.set_headers(headers.as_ref());
        let made = worker::web_sys::Response::new_with_opt_readable_stream_and_init(
            inner.body().as_ref(),
            &init,
        )?;
        Ok(Response::from(made))
    }
}

/// What the Worker tells artifact `aid`'s object of a site request's
/// visitor cookie, its `Cookie` header among `headers`
/// (`clax_http::clax_visitors::worker_told`): by the instance's keys once
/// known, the cookie of the name the instance gave; before, either name's.
fn visitor_told(
    headers: &worker::Headers,
    aid: &clax_core::ArtifactId,
) -> Result<Option<clax_http::clax_visitors::Told>> {
    let Some(cookie) = headers.get("cookie")? else {
        return Ok(None);
    };
    let Ok(value) = HeaderValue::from_str(&cookie) else {
        return Ok(None);
    };
    let mut map = axum::http::HeaderMap::new();
    map.insert(header::COOKIE, value);
    let facts = VISITOR_FACTS.get();
    let names: &[&str] = match facts {
        Some((_, name)) => &[name.as_str()],
        None => &[
            clax_http::site_access::VISITOR_COOKIE,
            clax_http::site_access::SECURE_VISITOR_COOKIE,
        ],
    };
    Ok(names.iter().find_map(|name| {
        let v = clax_http::hosted::cookie_value(&map, name)?;
        clax_http::clax_visitors::worker_told(facts.map(|(k, _)| k), aid, Some(&v))
    }))
}

/// Asks the instance its facts (`GET /_internal/worker-facts`): whether a
/// pass has sent every artifact its copy, the SHA-256 of the owner's token
/// ([`OWNER_TOKEN_SHA256`]) and its visitor keys ([`VISITOR_FACTS`]); an
/// answer without the keys fails, so the question is asked again.
async fn worker_facts(env: &Env) -> Result<()> {
    let req = Request::new(
        &format!("http://{INSTANCE_INTERNAL}{}", instance::WORKER_FACTS_PATH),
        worker::Method::Get,
    )?;
    let mut res = instance_stub(env)?.fetch_with_request(req).await?;
    if res.status_code() != 200 {
        return Err(worker::Error::RustError(format!(
            "the instance answered {}",
            res.status_code()
        )));
    }
    let v: Value = res.json().await?;
    if let Some(h) = v["owner_token_sha256"].as_str() {
        let _ = OWNER_TOKEN_SHA256.set(h.to_string());
    }
    if v["complete"].as_bool().unwrap_or(false) {
        SYNC_COMPLETE.store(SYNC_DONE, Ordering::Relaxed);
    }
    let keys =
        serde_json::from_value::<clax_http::site_access::VisitorKeys>(v["visitor_keys"].clone())
            .map_err(|_| worker::Error::RustError("the instance named no visitor keys".into()))?;
    let cookie = v["visitor_cookie"]
        .as_str()
        .ok_or_else(|| worker::Error::RustError("the instance named no visitor cookie".into()))?;
    let _ = VISITOR_FACTS.set((keys, cookie.to_string()));
    Ok(())
}

/// The `CF-IPCountry` the Worker forwards for a client Cloudflare places
/// in `cf` (`request.cf.country`: two letters, `T1` for Tor, `XX` for
/// unknown): the code as given when it is letters and digits alone, else
/// `None`, no header.
fn forwarded_country(cf: Option<String>) -> Option<String> {
    cf.map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty() && c.len() <= 8 && c.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// `req` for the instance's object ([`to_object`]).
async fn to_instance(env: &Env, req: Request) -> Result<Response> {
    to_object(env, None, req).await
}

/// The artifact whose room on the app host `path` is,
/// `/api/artifacts/<ID>/room` with a well-formed ID.
pub(crate) fn app_room(path: &str) -> Option<clax_core::ArtifactId> {
    match path.split('/').collect::<Vec<_>>().as_slice() {
        ["", "api", "artifacts", id, "room"] => clax_core::ArtifactId::parse(id).ok(),
        _ => None,
    }
}

/// The object a site host's request goes to: its artifact's own
/// (`clax::ClaxArtifactDo`, `get_by_name(<artifact ID>)`), and that
/// artifact.
fn site_object(
    env: &Env,
    sites: &SiteHosts,
    host: &str,
) -> Result<(worker::Stub, clax_core::ArtifactId)> {
    let Some(target) = sites.target(host) else {
        return Err(worker::Error::RustError(format!("{host} is no site host")));
    };
    let stub = env
        .durable_object(clax::CLAX_BINDING)?
        .get_by_name(target.artifact.as_str())?;
    Ok((stub, target.artifact))
}

/// `req` for `object` (the instance's with `None`), unless its declared
/// body is too large; a body of no declared length goes through
/// [`forward_undeclared`].
async fn to_object(env: &Env, object: Option<worker::Stub>, req: Request) -> Result<Response> {
    if let Some(res) = instance::refuse_declared(&req)? {
        return Ok(res);
    }
    let stub = match object {
        Some(s) => s,
        None => instance_stub(env)?,
    };
    if instance::undeclared_body(&req)? {
        return forward_undeclared(stub, req).await;
    }
    stub.fetch_with_request(req).await
}

/// `req`, whose body declares no length, for `stub`'s object, its
/// body relayed by the Worker ([`Relay`]) rather than handed on whole. The
/// object may answer before it has read the whole body (413 past its
/// limit, or 429), and the runtime fails any read of the Worker's request
/// stream once the Worker's response is sent, dropping the connection: a
/// body handed on whole is still being copied then. So once the object
/// answers, the Worker lets go of the request stream (which cancels it)
/// before it returns, and the relay ends.
async fn forward_undeclared(stub: worker::Stub, mut req: Request) -> Result<Response> {
    let held = Rc::new(std::cell::RefCell::new(Some(Box::pin(req.stream()?))));
    let body = wasm_streams::ReadableStream::from_stream(Relay(held.clone()));
    let mut init = worker::RequestInit::new();
    init.with_method(req.method())
        .with_headers(req.headers().clone())
        .with_body(Some(body.into_raw().into()));
    let relayed = Request::new_with_init(req.url()?.as_str(), &init)?;
    let res = stub.fetch_with_request(relayed).await;
    drop(held.borrow_mut().take());
    res
}

/// The body [`forward_undeclared`] relays: the request stream's chunks
/// while the Worker holds it, then its end.
struct Relay(Rc<std::cell::RefCell<Option<std::pin::Pin<Box<worker::ByteStream>>>>>);

impl futures_util::Stream for Relay {
    type Item = std::result::Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::task::Poll;
        let mut held = self.0.borrow_mut();
        let Some(stream) = held.as_mut() else {
            return Poll::Ready(None);
        };
        match stream.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(Ok(bytes))) => {
                Poll::Ready(Some(Ok(js_sys::Uint8Array::from(bytes.as_slice()).into())))
            }
            Poll::Ready(Some(Err(e))) => {
                *held = None;
                Poll::Ready(Some(Err(js_sys::Error::new(&e.to_string()).into())))
            }
            Poll::Ready(None) => {
                *held = None;
                Poll::Ready(None)
            }
        }
    }
}

/// Where the Worker sends a request (see the crate docs).
#[derive(Debug, PartialEq, Eq)]
enum Route<'a> {
    /// A call between objects (see Pushes), never forwarded: 404.
    Refused,
    /// `/_diag/…` ([`diag`]).
    Diag,
    /// `/git/…` ([`repos`]).
    Git,
    /// `/_dev/repos/…` ([`repos`]).
    DevRepos,
    /// `/do/{name}/…` with the test routes on: the spike's object `name`
    /// (`None` when the path names none).
    Spike(Option<&'a str>),
    /// A site host's request: the site routes in its artifact's own
    /// object, and nothing else, answer it (the UI's static files under
    /// `/_clax/` among them).
    Site,
    /// The retired content origin's (`RETIRED_CONTENT_ORIGIN`): the
    /// instance alone, which redirects an asset's old address to its site
    /// and answers anything else 404.
    Retired,
    /// The app host's: its static entries and files, else the instance.
    App,
}

/// The hosts [`route`] tells apart: the site domain's, and the retired
/// content origin's authority (`content.clax.dev`), when there is one.
struct Hosts<'a> {
    sites: &'a SiteHosts,
    retired: Option<&'a str>,
}

/// `origin`'s authority as a `Host` header names it (`host[:port]`);
/// `None` for an empty or malformed one.
fn authority(origin: &str) -> Option<String> {
    let u = worker::Url::parse(origin.trim()).ok()?;
    match (u.host_str(), u.port()) {
        (Some(h), Some(p)) => Some(format!("{h}:{p}")),
        (Some(h), None) => Some(h.to_string()),
        _ => None,
    }
}

/// Whether `host` (a `Host` header) is the site domain or a name under it
/// (its port, a trailing dot and case aside). The apex `localhost` is not:
/// with the local site domain it is the app host.
fn under_site_domain(host: &str, sites: &SiteHosts) -> bool {
    let name = match host.rsplit_once(':') {
        Some((n, p)) if p.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => host,
    };
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let domain = sites.domain();
    if name == domain {
        return domain != clax_http::host::LOCAL_SITE_DOMAIN;
    }
    name.strip_suffix(domain)
        .is_some_and(|rest| rest.ends_with('.'))
}

/// Whether `host` (a `Host` header) names no port or a numeric one, after
/// its name or a bracketed IPv6 literal (`[::1]:8787`).
fn port_well_formed(host: &str) -> bool {
    let rest = if host.starts_with('[') {
        match host.find(']') {
            Some(i) => &host[i + 1..],
            None => return false,
        }
    } else {
        host.find(':').map_or("", |i| &host[i..])
    };
    match rest.strip_prefix(':') {
        Some(port) => port.bytes().all(|b| b.is_ascii_digit()),
        None => rest.is_empty(),
    }
}

/// Classifies a request by its path, its URL's host (`url_host`) and its
/// `Host` header (`host`), the host first: `/_internal/` and the internal
/// hosts are refused on any host; a site host under `sites` is
/// [`Route::Site`] whatever its path, so no path-first route (`/git/`,
/// `/_diag/`, `/_dev/repos/`, `/do/`) is reached there; any other name
/// under the site domain (its apex, a nested name, an uppercase or
/// malformed ID, a trailing dot) is refused, never the app's, as is any
/// `Host` whose port is no number; the retired content origin is
/// [`Route::Retired`] whatever its path.
fn route<'a>(
    path: &'a str,
    url_host: Option<&str>,
    host: &str,
    hosts: &Hosts,
    spike: bool,
) -> Route<'a> {
    let sites = hosts.sites;
    let internal = [
        INSTANCE_INTERNAL,
        app_data::APP_DATA_INTERNAL,
        clax::CLAX_INTERNAL,
        shell::CLAX_SHELL_INTERNAL,
    ];
    if path.starts_with("/_internal/")
        || url_host.is_some_and(|h| internal.contains(&h))
        || internal.iter().any(|h| h.eq_ignore_ascii_case(host))
        || !port_well_formed(host)
    {
        return Route::Refused;
    }
    if sites.target(host).is_some() {
        return Route::Site;
    }
    if hosts.retired.is_some_and(|r| r.eq_ignore_ascii_case(host)) {
        return Route::Retired;
    }
    if under_site_domain(host, sites) {
        return Route::Refused;
    }
    if path.starts_with(diag::PREFIX) {
        return Route::Diag;
    }
    if path.starts_with("/git/") {
        return Route::Git;
    }
    if path.starts_with("/_dev/repos/") {
        return Route::DevRepos;
    }
    match path.strip_prefix("/do/").filter(|_| spike) {
        Some(rest) => Route::Spike(rest.split('/').next().filter(|n| !n.is_empty())),
        None => Route::App,
    }
}

/// The instance's object, named by `CLAX_INSTANCE` (`default` when unset).
pub(crate) fn instance_stub(env: &Env) -> Result<worker::Stub> {
    let name = env
        .var("CLAX_INSTANCE")
        .map(|v| v.to_string())
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "default".to_string());
    env.durable_object("CLAX_INSTANCE_DO")?.get_by_name(&name)
}

/// The host of calls to the instance's object from other objects and the
/// Worker's handlers (see Pushes).
pub const INSTANCE_INTERNAL: &str = "instance.internal";

/// Asks the instance to record the commits pushed to `artifact`'s
/// repository as versions published by `holder`; answers the status (200
/// when recorded, or when there was nothing to record).
pub(crate) async fn reconcile_pushes(
    env: &Env,
    artifact: &str,
    holder: &repos::tokens::Holder,
) -> Result<u16> {
    let body = json!({
        "artifact": artifact,
        "person": holder.person,
        "session": holder.session,
    });
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post)
        .with_body(Some(wasm_bindgen::JsValue::from_str(&body.to_string())));
    let req = Request::new_with_init(
        &format!("http://{INSTANCE_INTERNAL}/_internal/pushed"),
        &init,
    )?;
    Ok(instance_stub(env)?
        .fetch_with_request(req)
        .await?
        .status_code())
}

/// Whether the instance answers that `artifact` lies within the owner's
/// reach (`POST /_internal/reach`; see Pushes): what the diagnostics need
/// before they read or hand out its repository.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn owner_reaches(env: &Env, artifact: &str) -> Result<bool> {
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post)
        .with_body(Some(wasm_bindgen::JsValue::from_str(
            &json!({ "artifact": artifact }).to_string(),
        )));
    let req = Request::new_with_init(
        &format!("http://{INSTANCE_INTERNAL}/_internal/reach"),
        &init,
    )?;
    Ok(instance_stub(env)?
        .fetch_with_request(req)
        .await?
        .status_code()
        == 204)
}

/// Where the claxen's own sites' copies stand, as the instance answers
/// it (`GET /_internal/site-copies`; `instance::Host::site_copies`).
#[cfg(target_arch = "wasm32")]
pub(crate) async fn site_copies(env: &Env) -> Result<Response> {
    let req = Request::new(
        &format!("http://{INSTANCE_INTERNAL}{}", instance::SITE_COPIES_PATH),
        worker::Method::Get,
    )?;
    instance_stub(env)?.fetch_with_request(req).await
}

/// The consumer of the queue the Artifacts event subscription delivers to
/// (`queues.consumers` in `wrangler.jsonc`; see Pushes): each artifact a
/// pushed event names is reconciled once per batch; every other message is
/// acknowledged.
#[event(queue)]
async fn queue(batch: worker::MessageBatch<Value>, env: Env, _ctx: worker::Context) -> Result<()> {
    use worker::MessageExt;
    crate::log::init();
    let messages = batch.messages()?;
    let plan = clax_git::events::plan_batch(messages.iter().map(|m| m.body()));
    for i in plan.ack {
        messages[i].ack();
    }
    for (artifact, asked) in plan.reconcile {
        let done = match reconcile_pushes(&env, &artifact, &Default::default()).await {
            Ok(200) => true,
            // Answered and refused (a malformed call): retrying cannot help.
            Ok(status) if (400..500).contains(&status) => {
                worker::console_error!(
                    "recording the pushes to {artifact} was refused ({status}); acknowledging"
                );
                true
            }
            Ok(status) => {
                worker::console_error!("recording the pushes to {artifact} answered {status}");
                false
            }
            Err(e) => {
                worker::console_error!("recording the pushes to {artifact} failed: {e}");
                false
            }
        };
        for i in asked {
            if done {
                messages[i].ack();
            } else {
                messages[i].retry();
            }
        }
    }
    Ok(())
}

/// Whether `path` is one of the gallery shell's pages, which the daemon
/// serves as its shell page (`clax_server::router`): `/`, `/inbox`,
/// `/people`, `/tags`, `/admin`, `/settings`, `/me`, `/audit`, a Settings
/// screen (`/settings/<screen>`), and the Queues page with a queue's and a
/// report's views (`/queues`, `/queues/<qid>`, `/queues/<qid>/<tid>`).
fn shell_page(path: &str) -> bool {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    matches!(
        segs.as_slice(),
        [""] | ["inbox" | "people" | "tags" | "admin" | "settings" | "me" | "audit"]
            | ["settings", _]
            | ["queues"]
            | ["queues", _]
            | ["queues", _, _]
    ) && path.starts_with('/')
        && !segs.iter().skip(1).any(|s| s.is_empty())
}

/// The web UI's file for `path` from the static assets, with the headers
/// the daemon serves it with; `None` for a path the server answers, or a
/// file the assets lack.
async fn static_asset(env: &Env, path: &str, app_host: bool) -> Result<Option<HttpResponse>> {
    let (file, cache, entry) = match path {
        _ if app_host && shell_page(path) => ("/index.html".to_string(), "no-cache", true),
        _ => match path
            .strip_prefix("/_clax/")
            .and_then(clax_server::shell::asset_cache)
        {
            Some(cache) if !path.split('/').any(|c| c.starts_with('.')) => {
                (path.to_string(), cache, false)
            }
            _ => return Ok(None),
        },
    };
    let Ok(assets) = env.assets(WEB_BINDING) else {
        return Ok(None);
    };
    let mut res = assets
        .fetch(format!("https://assets.invalid{file}"), None)
        .await?;
    if !res.status().is_success() {
        return Ok(None);
    }
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if entry {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'"),
        );
        h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    if file.ends_with(".js") {
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/javascript"),
        );
    }
    // The embeddable overlay's files, as the daemon answers them: to any
    // origin, never with credentials, with their own content type.
    if let Some(ty) = file
        .strip_prefix("/_clax/")
        .and_then(clax_server::shell::embed_file)
    {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ty));
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.remove(header::ACCESS_CONTROL_ALLOW_CREDENTIALS);
    }
    Ok(Some(res))
}

/// Marks a static file served on site host `host` as the site layer marks
/// every site response (`clax_http::site_access::site_headers`), with no
/// `Access-Control-Allow-Origin` whatever the static assets sent: `public`
/// is a hosted instance's public origin, `None` on one that is not hosted.
fn site_static_headers(h: &mut axum::http::HeaderMap, public: Option<&str>, host: &str) {
    h.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    let secure = public.is_some_and(|o| o.starts_with("https://"));
    clax_http::site_access::site_headers(
        clax_http::site_access::SitePolicy {
            hosted: public,
            embed: None,
            secure,
            policy_set: false,
        },
        host,
        None,
        h,
    );
}

/// Durable Objects this isolate has constructed, to tell a warm object from
/// one rebuilt after eviction or hibernation.
static CONSTRUCTED: AtomicU32 = AtomicU32::new(0);

/// What every route shares: the object's one connection and its store.
#[derive(Clone)]
struct App {
    conn: Arc<Mutex<clax_do_vfs::Database>>,
    file: String,
    store: Arc<StoreHandle>,
    /// A random tag for this object instance.
    instance: u32,
    /// `CONSTRUCTED` when this instance was made.
    construction: u32,
}

/// The page store, for its counters. `DoPageStore` holds JS objects, which
/// are neither `Send` nor `Sync`; a Durable Object runs on one thread, and
/// axum's bounds are met by the wrapper `worker::send::SendWrapper`.
type StoreHandle = worker::send::SendWrapper<Rc<DoPageStore>>;

impl App {
    fn db(&self) -> MutexGuard<'_, clax_do_vfs::Database> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }
}

type ApiResult = std::result::Result<Json<Value>, (StatusCode, String)>;

fn fail(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn router(app: App) -> axum::Router {
    axum::Router::new()
        .route("/init", post(init))
        .route("/notes", post(add_note).get(list_notes))
        .route("/abort", post(abort_note))
        .route("/fill", post(fill))
        .route("/stats", get(stats))
        .route("/journal", post(journal_mode))
        .with_state(app)
}

async fn init(AxState(app): AxState<App>) -> ApiResult {
    app.db()
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS blobs (id INTEGER PRIMARY KEY, data BLOB NOT NULL);",
        )
        .map_err(fail)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct Body {
    body: String,
}

fn insert_note(db: &Connection, body: &str) -> rusqlite::Result<(i64, i64)> {
    db.execute("INSERT INTO notes (body) VALUES (?1)", params![body])?;
    let id = db.last_insert_rowid();
    let n = db.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?;
    Ok((id, n))
}

async fn add_note(AxState(app): AxState<App>, Query(q): Query<Body>) -> ApiResult {
    let (id, count) = insert_note(&app.db(), &q.body).map_err(fail)?;
    Ok(Json(json!({ "id": id, "count": count })))
}

async fn abort_note(AxState(app): AxState<App>, Query(q): Query<Body>) -> ApiResult {
    let mut db = app.db();
    let tx = db.transaction().map_err(fail)?;
    let (id, inside) = insert_note(&tx, &q.body).map_err(fail)?;
    tx.rollback().map_err(fail)?;
    let after: i64 = db
        .query_row("SELECT count(*) FROM notes", [], |r| r.get(0))
        .map_err(fail)?;
    Ok(Json(
        json!({ "rolled_back_id": id, "count_inside": inside, "count_after": after }),
    ))
}

async fn list_notes(AxState(app): AxState<App>) -> ApiResult {
    let db = app.db();
    let mut st = db
        .prepare("SELECT id, body FROM notes ORDER BY id")
        .map_err(fail)?;
    let notes: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "body": r.get::<_, String>(1)? }))
        })
        .map_err(fail)?
        .collect::<rusqlite::Result<_>>()
        .map_err(fail)?;
    Ok(Json(json!({ "notes": notes })))
}

#[derive(Deserialize)]
struct Fill {
    mb: u32,
}

async fn fill(AxState(app): AxState<App>, Query(q): Query<Fill>) -> ApiResult {
    let blobs = q.mb * 16;
    let mut db = app.db();
    let before = clax_do_vfs::stats(&app.file).unwrap_or_default();
    let tx = db.transaction().map_err(fail)?;
    tx.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
         INSERT INTO blobs (data) SELECT randomblob(65536) FROM n",
        params![blobs],
    )
    .map_err(fail)?;
    tx.commit().map_err(fail)?;
    let after = clax_do_vfs::stats(&app.file).unwrap_or_default();
    let pages: i64 = db
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .map_err(fail)?;
    Ok(Json(json!({
        "inserted_blobs": blobs,
        "page_count": pages,
        "store_commits": after.commits - before.commits,
        "chunks_written": after.chunk_writes - before.chunk_writes,
    })))
}

#[derive(Deserialize)]
struct Journal {
    mode: String,
}

async fn journal_mode(AxState(app): AxState<App>, Query(q): Query<Journal>) -> ApiResult {
    if q.mode.is_empty() || !q.mode.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err((StatusCode::BAD_REQUEST, "mode is a word".to_owned()));
    }
    let mode: String = app
        .db()
        .query_row(&format!("PRAGMA journal_mode={}", q.mode), [], |r| r.get(0))
        .map_err(fail)?;
    Ok(Json(json!({ "journal_mode": mode })))
}

#[derive(Deserialize)]
struct Stats {
    check: Option<u8>,
}

async fn stats(AxState(app): AxState<App>, Query(q): Query<Stats>) -> ApiResult {
    let db = app.db();
    let one = |sql: &str| -> std::result::Result<i64, (StatusCode, String)> {
        db.query_row(sql, [], |r| r.get(0)).map_err(fail)
    };
    let mut out = json!({
        "instance": app.instance,
        "construction": app.construction,
        "file": app.file,
        "page_size": one("PRAGMA page_size")?,
        "page_count": one("PRAGMA page_count")?,
        "notes": one("SELECT count(*) FROM notes").unwrap_or(-1),
        "blobs": one("SELECT count(*) FROM blobs").unwrap_or(-1),
        "journal_mode": db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0)).map_err(fail)?,
        "vfs": format!("{:?}", clax_do_vfs::stats(&app.file).unwrap_or_default()),
        "store_chunk_rows": app.store.chunk_rows(&app.file).map_err(fail)?,
        "do_sql_database_size": app.store.database_size(),
    });
    if q.check == Some(1) {
        out["integrity_check"] = db
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .map_err(fail)?
            .into();
        // A digest of every blob byte, to compare across restarts.
        let mut st = db
            .prepare("SELECT data FROM blobs ORDER BY id")
            .map_err(fail)?;
        let mut rows = st.query([]).map_err(fail)?;
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut bytes = 0u64;
        while let Some(r) = rows.next().map_err(fail)? {
            let b = r.get_ref(0).map_err(fail)?.as_blob().map_err(fail)?;
            bytes += b.len() as u64;
            for x in b {
                h = (h ^ u64::from(*x)).wrapping_mul(0x100_0000_01b3);
            }
        }
        out["blob_bytes"] = bytes.into();
        out["blob_fnv1a"] = format!("{h:016x}").into();
    }
    Ok(Json(out))
}

/// One database per object, in its own storage. The database is opened at
/// the first event; an open that fails answers that event with the reason
/// (503) and is tried again at the next, rather than aborting the isolate.
#[durable_object]
pub struct ClaxDb {
    state: State,
    opened: std::cell::RefCell<Option<(App, axum::Router)>>,
}

impl ClaxDb {
    /// The object's database and routes, opened now when they are not yet.
    fn opened(&self) -> Result<(App, axum::Router)> {
        if let Some(o) = self.opened.borrow().as_ref() {
            return Ok(o.clone());
        }
        let err = |what: &str, e: &dyn std::fmt::Display| {
            worker::Error::RustError(format!("ClaxDb: {what}: {e}"))
        };
        let store =
            Rc::new(DoPageStore::new(self.state.storage()).map_err(|e| err("the VFS tables", &e))?);
        let file = format!("{}.db", self.state.id());
        let conn = clax_do_vfs::open(&file, store.clone())
            .map_err(|e| err("the database does not open", &e))?;
        let app = App {
            conn: Arc::new(Mutex::new(conn)),
            file,
            store: Arc::new(worker::send::SendWrapper::new(store)),
            instance: (js_sys::Math::random() * f64::from(u32::MAX)) as u32,
            construction: CONSTRUCTED.fetch_add(1, Ordering::Relaxed) + 1,
        };
        let o = (app.clone(), router(app));
        *self.opened.borrow_mut() = Some(o.clone());
        Ok(o)
    }
}

impl DurableObject for ClaxDb {
    fn new(state: State, _env: Env) -> Self {
        crate::log::init();
        ClaxDb {
            state,
            opened: std::cell::RefCell::new(None),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        let (_, mut router) = match self.opened() {
            Ok(o) => o,
            Err(e) => {
                worker::console_error!("{e}");
                return Response::error(format!("{e}\n"), 503);
            }
        };
        let mut req = HttpRequest::try_from(req)?;
        // Strip `/do/{name}`.
        let path = req.uri().path();
        let rest = path
            .strip_prefix("/do/")
            .and_then(|r| r.find('/').map(|i| &r[i..]))
            .unwrap_or("/")
            .to_owned();
        if rest == "/ws" {
            let pair = WebSocketPair::new()?;
            self.state.accept_web_socket(&pair.server);
            return Response::from_websocket(pair.client);
        }
        let pq = match req.uri().query() {
            Some(q) => format!("{rest}?{q}"),
            None => rest,
        };
        *req.uri_mut() = pq
            .parse()
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let res = router
            .call(req)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        Response::try_from(res)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let WebSocketIncomingMessage::String(text) = message else {
            return ws.send_with_str("binary messages are not stored");
        };
        let (app, _) = self.opened()?;
        let reply = match insert_note(&app.db(), &text) {
            Ok((id, count)) => json!({
                "id": id,
                "count": count,
                "sockets": self.state.get_websockets().len(),
                "instance": app.instance,
                "construction": app.construction,
            }),
            Err(e) => json!({ "error": e.to_string() }),
        };
        ws.send_with_str(reply.to_string())
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        code: usize,
        reason: String,
        _clean: bool,
    ) -> Result<()> {
        ws.close(Some(code as u16), Some(reason))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{Hosts, Route, SiteHosts};

    /// [`super::route`] with no retired content origin.
    fn route<'a>(
        path: &'a str,
        url_host: Option<&str>,
        host: &str,
        sites: &SiteHosts,
        spike: bool,
    ) -> Route<'a> {
        let hosts = Hosts {
            sites,
            retired: None,
        };
        super::route(path, url_host, host, &hosts, spike)
    }

    /// Every header the Worker or an object sets for another is private,
    /// in any letter case: the earlier visitor's among them; a client's own
    /// Clax headers, which the server reads from clients, are not.
    #[test]
    fn the_worker_s_own_headers_are_private_and_a_client_s_are_not() {
        for name in [
            "x-clax-owner",
            "x-clax-sync-complete",
            "x-clax-earlier-visitor",
            "X-Clax-Earlier-Visitor",
            "x-clax-handed-path",
            "x-clax-handed-artifact",
            "x-clax-handed-host",
            "x-clax-handed-caller",
        ] {
            assert!(super::private_header(name), "{name}");
        }
        for name in [
            "authorization",
            "cookie",
            "x-clax-session",
            "x-clax-via",
            "x-clax-channel",
            "x-clax-call",
            "x-clax-git",
            "x-clax-reader",
            "x-clax-owner-proof",
            "x-clax-jobs-owner",
        ] {
            assert!(!super::private_header(name), "{name}");
        }
    }

    /// The Worker asks the instance its facts at its first request, and,
    /// after a question that failed, again no sooner than
    /// [`super::FACTS_RETRY_MS`] later.
    #[test]
    fn a_failed_question_is_asked_again_a_while_later() {
        assert!(super::facts_due(0, 1_000));
        let failed = 1_700_000_000_000;
        assert!(!super::facts_due(failed, failed));
        assert!(!super::facts_due(
            failed,
            failed + super::FACTS_RETRY_MS - 1
        ));
        assert!(super::facts_due(failed, failed + super::FACTS_RETRY_MS));
    }

    #[test]
    fn the_shell_pages_include_a_queues_and_a_reports_view() {
        for p in [
            "/",
            "/inbox",
            "/audit",
            "/settings/people",
            "/queues",
            "/queues/01J0000000000000000000000A",
            "/queues/01J0000000000000000000000A/01J0000000000000000000000B",
        ] {
            assert!(super::shell_page(p), "{p}");
        }
        for p in [
            "",
            "/queues/",
            "/queues//t",
            "/queues/q/t/x",
            "/a/7q3k9mzx2b4t",
            "/people/x",
            "/_clax/app.js",
        ] {
            assert!(!super::shell_page(p), "{p}");
        }
    }

    #[test]
    fn the_retired_content_origin_goes_to_the_instance_whatever_its_path() {
        let sites = SiteHosts::new("clax.run").unwrap();
        let retired_host = super::authority("https://content.clax.example.com");
        let hosts = Hosts {
            sites: &sites,
            retired: retired_host.as_deref(),
        };
        let retired = "content.clax.example.com";
        for path in [
            "/_blob/x",
            "/git/a.git/info/refs",
            "/_diag/bindings",
            "/",
            "/do/n/x",
        ] {
            assert_eq!(
                super::route(path, Some(retired), retired, &hosts, true),
                Route::Retired,
                "{path}"
            );
        }
        assert_eq!(
            super::route("/_internal/x", Some(retired), retired, &hosts, true),
            Route::Refused
        );
        assert_eq!(super::route("/", Some(APP), APP, &hosts, true), Route::App);
        assert_eq!(super::authority(""), None);
        assert_eq!(
            super::authority("http://127.0.0.1:8788").as_deref(),
            Some("127.0.0.1:8788")
        );
    }

    const SITE: &str = "abcdefghjkmn.clax.run";
    const APP: &str = "clax.example.com";

    #[test]
    fn a_site_host_reaches_no_path_first_route() {
        let sites = SiteHosts::new("clax.run").unwrap();
        let first = [
            "/git/a-abcdefghjkmn.git/info/refs",
            "/_diag/bindings",
            "/_dev/repos/x",
            "/do/n/notes",
            "/mcp",
            "/api/artifacts",
            "/_worker/hibernate",
        ];
        for path in first {
            for host in [SITE, "abcdefghjkmn.clax.run:443", "abcdefghjkmn.CLAX.RUN"] {
                assert_eq!(
                    route(path, Some(host), host, &sites, true),
                    Route::Site,
                    "{host}{path}"
                );
            }
        }
        // The same paths on the app host reach their routes.
        assert_eq!(route(first[0], Some(APP), APP, &sites, true), Route::Git);
        assert_eq!(route(first[1], Some(APP), APP, &sites, true), Route::Diag);
        assert_eq!(
            route(first[2], Some(APP), APP, &sites, true),
            Route::DevRepos
        );
        assert_eq!(
            route(first[3], Some(APP), APP, &sites, true),
            Route::Spike(Some("n"))
        );
        assert_eq!(
            route("/do/", Some(APP), APP, &sites, true),
            Route::Spike(None)
        );
        assert_eq!(route(first[3], Some(APP), APP, &sites, false), Route::App);
        assert_eq!(route("/mcp", Some(APP), APP, &sites, true), Route::App);
    }

    #[test]
    fn only_an_artifacts_room_on_the_app_host_is_its_room() {
        assert_eq!(
            super::app_room("/api/artifacts/abcdefghjkmn/room").map(|a| a.as_str().to_string()),
            Some("abcdefghjkmn".to_string())
        );
        for p in [
            "/api/artifacts/x/room",
            "/api/artifacts//room",
            "/api/artifacts/abcdefghjkmn/room/x",
            "/api/artifacts/abcdefghjkmn/live",
            "/_clax/api/room",
            "/api/artifacts/abcdefghjkmn",
        ] {
            assert!(super::app_room(p).is_none(), "{p}");
        }
    }

    #[test]
    fn calls_between_objects_are_refused_on_every_host() {
        let sites = SiteHosts::new("clax.run").unwrap();
        for host in [SITE, APP] {
            assert_eq!(
                route("/_internal/pushed", Some(host), host, &sites, true),
                Route::Refused
            );
        }
        for internal in [
            super::INSTANCE_INTERNAL,
            super::app_data::APP_DATA_INTERNAL,
            super::clax::CLAX_INTERNAL,
            super::shell::CLAX_SHELL_INTERNAL,
        ] {
            assert_eq!(
                route("/", Some(internal), APP, &sites, true),
                Route::Refused,
                "{internal} in the URL"
            );
            assert_eq!(
                route("/", Some(APP), internal, &sites, true),
                Route::Refused,
                "{internal} as the Host"
            );
        }
    }

    #[test]
    fn only_hosts_under_the_site_domain_are_sites() {
        let sites = SiteHosts::new("clax.run").unwrap();
        for host in [
            "abcdefghjkmn.localhost:8787",
            APP,
            "clax.run.evil.com",
            "xclax.run",
            "[::1]:8787",
            "[::1]",
        ] {
            assert_eq!(
                route("/", Some(host), host, &sites, true),
                Route::App,
                "{host}"
            );
        }
        // Any other name under the site domain is no site, and never the app.
        for host in [
            "clax.run",
            "CLAX.RUN:443",
            "clax.run.",
            "a.b.clax.run",
            "abcdefghjkmn.a.clax.run",
            "ABCDEFGHJKMN.clax.run",
            "abcdefghjkmn.clax.run.",
            "abcdefghjkm.clax.run",
            "abcdefghjkmn0.clax.run",
            // A port that is no number, on a site host or any other.
            "abcdefghjkmn.clax.run:x",
            "abc.clax.run:x",
            "abcdefghjkmn.clax.run:443:1",
            "app.example.com:x",
            "[::1]x",
        ] {
            for path in ["/", "/_diag/x", "/_dev/repos/x", "/mcp"] {
                assert_eq!(
                    route(path, Some(host), host, &sites, true),
                    Route::Refused,
                    "{host}{path}"
                );
            }
        }
        let local = SiteHosts::local();
        // The local apex is the app host; names under it are not.
        assert_eq!(
            route("/", Some("localhost"), "localhost:8787", &local, true),
            Route::App
        );
        assert_eq!(
            route(
                "/",
                Some("a.b.localhost"),
                "a.b.localhost:8787",
                &local,
                true
            ),
            Route::Refused
        );
        let host = "abcdefghjkmn.localhost:8787";
        assert_eq!(
            route(
                "/_diag/x",
                Some("abcdefghjkmn.localhost"),
                host,
                &local,
                true
            ),
            Route::Site
        );
    }

    /// A page view's report goes to the object serving the site, with the
    /// country Cloudflare names, never the client's.
    #[test]
    fn a_page_views_country_is_cloudflares_alone() {
        assert_eq!(
            super::PAGE_VIEW_PATH,
            format!("{}analytics", clax_server::routes::site_api::PREFIX)
        );
        let sites = SiteHosts::new("clax.run").unwrap();
        assert_eq!(
            route(super::PAGE_VIEW_PATH, Some(SITE), SITE, &sites, false),
            Route::Site
        );
        // A report with a service worker's header still takes Cloudflare's
        // country, never the one it sent.
        assert_eq!(
            super::site_first(super::PAGE_VIEW_PATH, true),
            super::SiteFirst::PageView
        );
        assert_eq!(
            super::site_first(super::PAGE_VIEW_PATH, false),
            super::SiteFirst::PageView
        );
        assert_eq!(super::site_first("/sw.js", true), super::SiteFirst::Object);
        assert_eq!(
            super::site_first("/_clax/bridge.js", false),
            super::SiteFirst::Files
        );
        let fwd = |c: Option<&str>| super::forwarded_country(c.map(String::from));
        assert_eq!(fwd(Some("DE")).as_deref(), Some("DE"));
        assert_eq!(fwd(Some("T1")).as_deref(), Some("T1"));
        assert_eq!(fwd(Some(" XX ")).as_deref(), Some("XX"));
        // None, or nothing a header could carry: the client's is removed.
        for c in [None, Some(""), Some("D\nE"), Some("DE, US"), Some("ÄÖ")] {
            assert_eq!(fwd(c), None, "{c:?}");
        }
    }

    #[test]
    fn a_site_hosts_static_file_has_the_site_headers_and_no_cors() {
        use axum::http::{HeaderMap, HeaderValue, header};
        let file = |ct: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
            h.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            h
        };
        let host = "abcdefghjkmn.clax.run";
        let mut h = file("text/javascript");
        super::site_static_headers(&mut h, Some("https://clax.example"), host);
        assert!(h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
        assert_eq!(h[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(h["cross-origin-resource-policy"], "same-origin");
        assert_eq!(
            h[header::STRICT_TRANSPORT_SECURITY],
            clax_http::site_access::HSTS
        );
        let mut page = file("text/html; charset=utf-8");
        super::site_static_headers(&mut page, Some("https://clax.example"), host);
        assert_eq!(
            page[header::CONTENT_SECURITY_POLICY],
            clax_http::content_policy::lockdown("frame-ancestors 'self' https://clax.example")
                .as_str()
        );
        // Not hosted: no HSTS, and the local shell frames it.
        let mut local = file("text/html");
        super::site_static_headers(&mut local, None, "abcdefghjkmn.localhost:8787");
        assert!(local.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
        assert!(local.get(header::STRICT_TRANSPORT_SECURITY).is_none());
        assert_eq!(
            local[header::CONTENT_SECURITY_POLICY],
            clax_http::content_policy::lockdown(
                "frame-ancestors 'self' http://localhost:8787 http://127.0.0.1:8787"
            )
            .as_str()
        );
    }
}
