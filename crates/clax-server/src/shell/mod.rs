//! Serves the web UI (the daemon's [`FileTree`], `AppState::web`): the
//! shell's two entries (the gallery and the artifact view) and static
//! assets. `boot` is the first-load data of `/a/…`, `gallery` the gallery
//! pages', `signin` a hosted daemon's sign-in and landing pages', `route`
//! how a shell path parses, and `get_page` the Get in Clax page of an app
//! and its app links.

pub mod boot;
pub mod gallery;
pub mod get_page;
pub mod route;
pub mod signin;

use crate::routes::artifacts::path;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::embedded::FileTree;
use clax_core::quickstart::with_reel_mark;
use clax_http::error::ApiError;
use clax_http::http_cache::{self, IMMUTABLE, REVALIDATE};

/// Where the bridge bundle sits in the web UI.
const BRIDGE: &str = "_clax/bridge.js";

/// A short content hash: the first 12 hex digits of a SHA-256.
fn short_hash(sha256: &[u8; 32]) -> String {
    sha256[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// The bridge version of `web`: a short hash of its bridge bundle, which
/// bridge tags carry as `/_clax/bridge.js?v=<version>`. Empty when the UI is
/// not built. A tree read from disk is rehashed whenever the bundle's
/// modification time or size changes ([`clax_core::embedded::DiskTree`]),
/// so a bridge rebuilt under a running daemon gets a new version.
pub fn bridge_version(web: &dyn FileTree) -> String {
    web.sha256(BRIDGE)
        .map(|h| short_hash(&h))
        .unwrap_or_default()
}

/// Where the app's transport script sits in the web UI.
const TRANSPORT: &str = "_clax/transport.js";

/// The transport's version: a short hash of `/_clax/transport.js`, which an
/// embedded core's shell documents name as `?v=<version>`
/// ([`boot::with_embed_meta`]). Empty when the UI is not built.
pub fn transport_version(web: &dyn FileTree) -> String {
    web.sha256(TRANSPORT)
        .map(|h| short_hash(&h))
        .unwrap_or_default()
}

/// The transport's version for an embedded core's shell documents; empty
/// (and not hashed) when the core is not embedded.
fn embedded_transport(s: &clax_http::state::AppState) -> String {
    if s.embed.is_some() {
        transport_version(&*s.web)
    } else {
        String::new()
    }
}

/// The `Cache-Control` of a file named by version (the bridge, the
/// transport): in a release build, immutable at the URL naming the version
/// of the bytes served (`?v=<hash of them>`) and revalidated at any other;
/// in a debug build, where the file can change under the same daemon,
/// always revalidated.
fn versioned_cache_control(query: Option<&str>, served: &str) -> &'static str {
    let v = query
        .unwrap_or("")
        .split('&')
        .find_map(|kv| kv.strip_prefix("v="));
    if !cfg!(debug_assertions) && v == Some(served) {
        IMMUTABLE
    } else {
        REVALIDATE
    }
}

/// A shell page, which no other page may frame: the shell holds the viewer's
/// consent and comment controls, and a page that framed it could lay its own
/// content over them or post to it. `frame-ancestors 'none'` is its own
/// policy and restricts nothing else; `X-Frame-Options` covers browsers
/// without CSP.
fn unframeable(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    res
}

/// An entry of the shell (`index.html` or `artifact.html`) as an HTML page
/// with no bootstrap block (its marker removed), marked for an embedding
/// app's transport when the core is embedded ([`boot::with_embed_meta`]).
fn entry(
    s: &clax_http::state::AppState,
    req: &HeaderMap,
    name: &str,
) -> Result<Response, ApiError> {
    entry_with(s, req, name, None)
}

/// [`entry`] with `boot` (a bootstrap block's JSON, escaped by
/// [`boot::script_json`]) at its marker when given.
fn entry_with(
    s: &clax_http::state::AppState,
    req: &HeaderMap,
    name: &str,
    block: Option<&str>,
) -> Result<Response, ApiError> {
    let Some(f) = s.web.get(name) else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ui_not_built",
            "the web UI has not been built; run `just web`",
        ));
    };
    let block = block.map(boot::boot_script).unwrap_or_default();
    let page = String::from_utf8_lossy(&f.data).replacen(boot::BOOT_MARK, &block, 1);
    Ok(unframeable(http_cache::html(
        req,
        &boot::with_embed_meta(&page, s.embed.as_ref(), &embedded_transport(s)),
    )))
}

/// A page of the bundled Terms of Service or Privacy Policy
/// (`terms.html`, `privacy.html`, rendered from `docs/legal` by the web
/// build).
pub fn legal_page(
    s: &clax_http::state::AppState,
    req: &HeaderMap,
    name: &str,
) -> Result<Response, ApiError> {
    // A static page, not the shell: no embedding transport is marked in it.
    match s.web.get(name) {
        Some(f) => Ok(unframeable(http_cache::html(
            req,
            &String::from_utf8_lossy(&f.data),
        ))),
        None => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ui_not_built",
            "the web UI has not been built; run `just web`",
        )),
    }
}

/// A file of the landing page, `file` relative to the quickstart `release`
/// (`clax_server::hosted`'s `/start/`): its pages as static pages only
/// their own origin may frame (the shell's landing entry frames
/// `index.html`), and each other file by its extension, revalidated by its
/// `ETag`. Names starting with a dot are never served.
pub fn landing_file(
    release: &clax_core::quickstart::Release,
    req: &HeaderMap,
    file: &str,
    reel: bool,
) -> Result<Response, ApiError> {
    let hidden = file.split('/').any(|c| c.starts_with('.') || c.is_empty());
    let Some(data) = (!hidden).then(|| release.files.get(file)).flatten() else {
        return Err(ApiError::not_found());
    };
    if file.ends_with(".html") {
        let text = String::from_utf8_lossy(data);
        let text = if reel && file == "index.html" {
            with_reel_mark(&text)
        } else {
            text.into_owned()
        };
        let mut res = http_cache::html(req, &text);
        let h = res.headers_mut();
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'self'"),
        );
        h.insert(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        );
        return Ok(res);
    }
    let ct = mime_guess::from_path(file)
        .first_or_octet_stream()
        .to_string();
    Ok(http_cache::tagged(req, data, REVALIDATE, || {
        (
            [
                (header::CONTENT_TYPE, ct),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            data.clone(),
        )
            .into_response()
    }))
}

/// The meta that tells the landing page its reel is served beside it
/// (`web/quickstart/index.html` lays the reel out from its first paint).
pub use clax_core::quickstart::REEL_MARK;

/// The gallery shell's pages (`/`, `/inbox`, `/tags`, `/queues…`,
/// `/settings` and `/settings/<screen>`; the pages that moved into
/// Settings are sent there, [`moved_page`]): the gallery's entry,
/// which shows the page its path names, with the first-load data of that
/// page ([`gallery`]: what its routes answer this browser, asked of them
/// in process through `instance`'s router, at once and each within the
/// API's timeout; a route that fails or is slow leaves its field out, and
/// a page load whose answers would not be the shell's own gets none).
///
/// The page differs by viewer, read from cookies: it is `private,
/// no-cache` with `Vary: Cookie`, as the artifact page is, and its `ETag`
/// is over the exact bytes sent, so a revalidation answers `304` only for
/// the same bytes. A cookie a route sets in its answer is set by the page.
pub async fn gallery_page(
    axum::extract::State(s): axum::extract::State<clax_http::state::AppState>,
    _d: clax_http::agent::DeniedToGrants,
    instance: Option<axum::Extension<std::sync::Arc<crate::integrations::instance::Instance>>>,
    uri: axum::http::Uri,
    extensions: axum::http::Extensions,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    let assembled = match &instance {
        Some(axum::Extension(i)) => {
            gallery::assemble(&s, i, uri.path(), &req, &uri, &extensions).await
        }
        None => None,
    };
    let (block, cookies) = assembled.unzip();
    let mut res = entry_with(&s, &req, "index.html", block.as_deref())?;
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(PRIVATE_REVALIDATE),
    );
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    for c in cookies.into_iter().flatten() {
        h.append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// Where a page that moved into Settings is now, as
/// `web/shell/src/settings/moved.ts` reads it: `/people`, `/me` and
/// `/audit` to their screens, `/admin` to the screen its `tab` names (the
/// roles screen by default), each keeping the rest of its query. `None`
/// for any other path.
pub fn moved_to(path: &str, query: Option<&str>) -> Option<String> {
    let pairs: Vec<(String, String)> = query
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    let (screen, keep): (&str, Vec<&(String, String)>) = match path {
        "/people" => ("people", pairs.iter().collect()),
        "/me" => ("claxbot", pairs.iter().collect()),
        "/audit" => ("audit", pairs.iter().collect()),
        "/admin" => {
            let tab = pairs
                .iter()
                .find(|(k, _)| k == "tab")
                .map_or("people", |(_, v)| v.as_str());
            let screen = match tab {
                "provider" => "provider",
                "web" => "web",
                "pricing" => "pricing",
                "usage" => "usage",
                _ => "roles",
            };
            (screen, pairs.iter().filter(|(k, _)| k != "tab").collect())
        }
        _ => return None,
    };
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in keep {
        q.append_pair(k, v);
    }
    let q = q.finish();
    Some(if q.is_empty() {
        format!("/settings/{screen}")
    } else {
        format!("/settings/{screen}?{q}")
    })
}

/// A page that moved into Settings ([`moved_to`]): a `308` to its screen,
/// so the browser loads that page alone, never the shell twice. Refused to
/// agents and grants, as the shell's pages are.
pub async fn moved_page(_d: clax_http::agent::DeniedToGrants, uri: axum::http::Uri) -> Response {
    match moved_to(uri.path(), uri.query()) {
        Some(to) => (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response(),
        None => ApiError::not_found().into_response(),
    }
}

/// The gallery's entry with no first-load data.
pub fn bare_gallery(s: &clax_http::state::AppState, req: &HeaderMap) -> Result<Response, ApiError> {
    entry(s, req, "index.html")
}

/// A hosted daemon's sign-in page or landing page: the gallery's entry,
/// which shows the page its path names, with that page's first-load data
/// ([`signin`]) where the daemon's instance is at hand. It differs by
/// viewer: `no-store` (history loads it again rather than show another
/// session's), with `Vary: Cookie`. A cookie a route sets in its answer
/// is set by the page.
pub async fn auth_page(
    s: &clax_http::state::AppState,
    instance: Option<&crate::integrations::instance::Instance>,
    uri: &axum::http::Uri,
    extensions: &axum::http::Extensions,
    req: &HeaderMap,
) -> Result<Response, ApiError> {
    let assembled = match instance {
        Some(i) => signin::assemble(s, i, uri, req, extensions).await,
        None => None,
    };
    let (block, cookies) = assembled.unzip();
    let mut res = entry_with(s, req, "index.html", block.as_deref())?;
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    for c in cookies.into_iter().flatten() {
        h.append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// `/a/…`: `artifact.html` with the first-load data ([`boot`]), or the
/// gallery for a path that names no artifact (the shell shows the gallery for
/// it too).
///
/// The data is the API's, so it follows the API's host rule
/// ([`clax_http::auth::request_host_allowed`], checked before anything is read):
/// a request whose `Host` the API would refuse (a DNS name rebound to this
/// machine) gets the bare entry, whose own API calls then fail. So does a
/// load another site's page started ([`gallery::answers_as_shell`]). A store error
/// or a store slower than the API's timeout also gives the bare entry, and
/// the shell loads the data itself.
///
/// Where the daemon's instance is at hand, the block also carries what
/// decides the top bar's optional controls ([`boot::deciders`]), asked
/// beside the store's data; a cookie one of their routes sets in its
/// answer is set by the page, also where the block is left out.
///
/// The page differs by viewer and frame mode, both read from cookies: it is
/// `private, no-cache` with `Vary: Cookie`, and its `ETag` is over the exact
/// bytes sent, so a revalidation answers `304` only for the same bytes.
pub async fn artifact_page(
    axum::extract::State(s): axum::extract::State<clax_http::state::AppState>,
    d: clax_http::agent::DeniedToGrants,
    instance: Option<axum::Extension<std::sync::Arc<crate::integrations::instance::Instance>>>,
    uri: axum::http::Uri,
    extensions: axum::http::Extensions,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    // The page embeds the artifact, its versions and threads for the browser
    // (spec §7.5): agents read them through the routes the filter covers.
    d.refuse_agents()?;
    let route = route::parse_shell_path(uri.path());
    // The Get in Clax page has routes of its own (`get_page::page`).
    if !matches!(route, route::ShellRoute::Artifact { .. }) {
        return entry(&s, &req, "index.html");
    }
    let Some(f) = s.web.get("artifact.html") else {
        return entry(&s, &req, "artifact.html");
    };
    let template = String::from_utf8_lossy(&f.data).into_owned();
    // The data is what the shell's own requests would be answered: not for
    // a host the API refuses or a load another site's page started. Each
    // gets the page with no data, and the shell loads it with requests of
    // its own.
    let id = match &route {
        route::ShellRoute::Artifact { id, .. } => id.as_str().to_string(),
        _ => String::new(),
    };
    let (mut injected, decided) = if gallery::answers_as_shell(&req, &uri, &extensions) {
        let deciders = async {
            match &instance {
                Some(axum::Extension(i)) => {
                    boot::deciders(&s, i, &id, &uri, &req, &extensions).await
                }
                None => None,
            }
        };
        futures::join!(
            within(
                s.request_timeout,
                boot::assemble(&s, route, uri.query(), &req, &extensions),
            ),
            deciders
        )
    } else {
        (None, None)
    };
    // A cookie the deciders' routes set is the page's even where the block
    // is left out (the route made what the cookie names: a viewer).
    let mut cookies = Vec::new();
    if let Some((d, c)) = decided {
        if let Some(i) = injected.as_mut() {
            i.boot = boot::with_field(&i.boot, "deciders", &d);
        }
        cookies = c;
    }
    let mut res = artifact_entry(&s, &req, &template, injected.as_ref());
    for c in cookies {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}

/// `template` (the built `artifact.html`) as the artifact page, with
/// `injected` at its markers or with none.
fn artifact_entry(
    s: &clax_http::state::AppState,
    req: &HeaderMap,
    template: &str,
    injected: Option<&boot::Injected>,
) -> Response {
    let page = boot::with_embed_meta(
        &boot::inject(template, injected),
        s.embed.as_ref(),
        &embedded_transport(s),
    );
    let mut res = http_cache::html(req, &page);
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(PRIVATE_REVALIDATE),
    );
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    unframeable(res)
}

/// `pages` (the router's own list of the shell's pages) as a router that
/// answers each with its entry and no data, reading no store: the app's
/// own page, the same for everyone ([`app_for_the_refused`]). No page's
/// handler runs: [`bare_page`] answers in its place. Any other address is
/// answered 404.
pub fn bare_pages(
    pages: axum::Router<clax_http::state::AppState>,
    state: &clax_http::state::AppState,
) -> axum::Router {
    pages
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            bare_page,
        ))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .with_state(state.clone())
}

/// The entry of the page a request's path names, with no data: the Get in
/// Clax page's, an artifact's, or the gallery's ([`route::parse_shell_path`]);
/// for a page that moved into Settings, the `308` to its screen
/// ([`moved_to`]).
async fn bare_page(
    axum::extract::State(s): axum::extract::State<clax_http::state::AppState>,
    req: axum::extract::Request,
    _handler: axum::middleware::Next,
) -> Response {
    // A page that moved into Settings is sent there, as [`moved_page`]
    // sends it: the address alone says where.
    if let Some(to) = moved_to(req.uri().path(), req.uri().query()) {
        return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response();
    }
    let h = req.headers();
    let res = match route::parse_shell_path(req.uri().path()) {
        route::ShellRoute::Get { .. } => Ok(get_page::bare_page(&s)),
        route::ShellRoute::Artifact { .. } => match s.web.get("artifact.html") {
            Some(f) => Ok(artifact_entry(
                &s,
                h,
                &String::from_utf8_lossy(&f.data),
                None,
            )),
            None => entry(&s, h, "artifact.html"),
        },
        route::ShellRoute::Gallery => entry(&s, h, "index.html").map(|mut res| {
            let h = res.headers_mut();
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(PRIVATE_REVALIDATE),
            );
            h.insert(header::VARY, HeaderValue::from_static("Cookie"));
            res
        }),
    };
    res.unwrap_or_else(IntoResponse::into_response)
}

/// Middleware of a local daemon, around its gate: a page load the gate
/// refuses for want of a credential
/// ([`clax_http::local_trust::NoCredential`]) is answered with the app's
/// own page when its address is one of the shell's (`bare`,
/// [`bare_pages`]): the same file for everyone, with nothing read from the
/// store, as its scripts and styles are served to anyone already. The app
/// then asks with what the browser holds (an owner browser session's proof,
/// `web/shell/src/owner-proof.ts`) and shows what it is given, or how to
/// open Clax when it holds nothing (`web/shell/src/cold-browser.ts`).
/// Every navigation of a local owner's browser is such a load: it carries
/// the session's cookie and never its proof. It admits nothing: the
/// request stays refused, and the answer is a page anyone may hold.
pub async fn app_for_the_refused(
    axum::extract::State(bare): axum::extract::State<axum::Router>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use tower::ServiceExt as _;
    // Only a page load is answered with a page: a refused write or fetch
    // keeps its refusal.
    let again = clax_http::local_trust::page_load(req.method(), req.uri().path(), req.headers())
        .then(|| {
            let mut again = axum::extract::Request::new(axum::body::Body::empty());
            *again.method_mut() = req.method().clone();
            *again.uri_mut() = req.uri().clone();
            *again.headers_mut() = req.headers().clone();
            again
        });
    let res = next.run(req).await;
    let Some(again) = again else {
        return res;
    };
    if res
        .extensions()
        .get::<clax_http::local_trust::NoCredential>()
        .is_none()
    {
        return res;
    }
    // The app's page when there is one to give (or, for a page that moved
    // into Settings, the redirect to its screen): not for an address that
    // is no page of the shell's, nor on a daemon with no web UI built,
    // which keep the refusal.
    let Ok(page) = bare.oneshot(again).await;
    if page.status().is_success()
        || page.status() == StatusCode::NOT_MODIFIED
        || page.status() == StatusCode::PERMANENT_REDIRECT
    {
        page
    } else {
        res
    }
}

/// The bootstrap `assemble` makes, or none (logged) when it fails or takes
/// longer than `limit`: the page is then served bare, and the shell loads the
/// data itself.
async fn within(
    limit: std::time::Duration,
    assemble: impl std::future::Future<Output = Result<Option<boot::Injected>, ApiError>>,
) -> Option<boot::Injected> {
    match clax_rt::time::timeout(limit, assemble).await {
        Ok(Ok(i)) => i,
        Ok(Err(e)) => {
            tracing::warn!(error = ?e, "artifact page served without its bootstrap");
            None
        }
        Err(_) => {
            tracing::warn!(?limit, "artifact page bootstrap timed out");
            None
        }
    }
}

/// The artifact page's `Cache-Control`: it carries one viewer's data, so no
/// shared cache may store it, and the browser asks before every use.
pub const PRIVATE_REVALIDATE: &str = "private, no-cache";

/// Where the runtime contract's type definitions are served under `/_clax/`.
const CONTRACT_PREFIX: &str = "contract/0.2.61/";

/// Clax's additions to the contract (`web/contract/clax-extensions.d.ts`),
/// served under `/_clax/` beside the unchanged 0.2.61 files.
const EXTENSIONS_PATH: &str = "contract/clax-extensions.d.ts";
const EXTENSIONS: &str = include_str!("../../../../web/contract/clax-extensions.d.ts");

/// The type definitions of runtime contract 0.2.61 (`web/contract/0.2.61/`),
/// claude.ai's files byte for byte, built into the binary so agents can read
/// them from their daemon at `/_clax/contract/0.2.61/<name>.d.ts`.
const CONTRACT_FILES: &[(&str, &str)] = &[
    (
        "artifact.d.ts",
        include_str!("../../../../web/contract/0.2.61/artifact.d.ts"),
    ),
    (
        "assets.d.ts",
        include_str!("../../../../web/contract/0.2.61/assets.d.ts"),
    ),
    (
        "claude.d.ts",
        include_str!("../../../../web/contract/0.2.61/claude.d.ts"),
    ),
    (
        "comments.d.ts",
        include_str!("../../../../web/contract/0.2.61/comments.d.ts"),
    ),
    (
        "db.d.ts",
        include_str!("../../../../web/contract/0.2.61/db.d.ts"),
    ),
    (
        "downloads.d.ts",
        include_str!("../../../../web/contract/0.2.61/downloads.d.ts"),
    ),
    (
        "files.d.ts",
        include_str!("../../../../web/contract/0.2.61/files.d.ts"),
    ),
    (
        "mcp.d.ts",
        include_str!("../../../../web/contract/0.2.61/mcp.d.ts"),
    ),
    (
        "permissions.d.ts",
        include_str!("../../../../web/contract/0.2.61/permissions.d.ts"),
    ),
    (
        "room.d.ts",
        include_str!("../../../../web/contract/0.2.61/room.d.ts"),
    ),
    (
        "sample.d.ts",
        include_str!("../../../../web/contract/0.2.61/sample.d.ts"),
    ),
    (
        "self.d.ts",
        include_str!("../../../../web/contract/0.2.61/self.d.ts"),
    ),
    (
        "user.d.ts",
        include_str!("../../../../web/contract/0.2.61/user.d.ts"),
    ),
];

/// Where Clax's own contract version is served under `/_clax/`.
const CLAX_CONTRACT_PREFIX: &str = "contract/0.3.0/";

/// The type definitions of Clax's contract `0.3.0` (`web/contract/0.3.0/`):
/// 0.2.61's, with what each artifact's own site changes (a `db` level for
/// visitors of a site open to the world, `public`; assets at
/// `/_clax/blob/<id>`; an artifact that declares `db`, `assets` or
/// `comments` may be opened to the world), served at
/// `/_clax/contract/0.3.0/<name>.d.ts`.
const CLAX_CONTRACT_FILES: &[(&str, &str)] = &[
    (
        "artifact.d.ts",
        include_str!("../../../../web/contract/0.3.0/artifact.d.ts"),
    ),
    (
        "assets.d.ts",
        include_str!("../../../../web/contract/0.3.0/assets.d.ts"),
    ),
    (
        "claude.d.ts",
        include_str!("../../../../web/contract/0.3.0/claude.d.ts"),
    ),
    (
        "comments.d.ts",
        include_str!("../../../../web/contract/0.3.0/comments.d.ts"),
    ),
    (
        "db.d.ts",
        include_str!("../../../../web/contract/0.3.0/db.d.ts"),
    ),
    (
        "downloads.d.ts",
        include_str!("../../../../web/contract/0.3.0/downloads.d.ts"),
    ),
    (
        "files.d.ts",
        include_str!("../../../../web/contract/0.3.0/files.d.ts"),
    ),
    (
        "mcp.d.ts",
        include_str!("../../../../web/contract/0.3.0/mcp.d.ts"),
    ),
    (
        "permissions.d.ts",
        include_str!("../../../../web/contract/0.3.0/permissions.d.ts"),
    ),
    (
        "room.d.ts",
        include_str!("../../../../web/contract/0.3.0/room.d.ts"),
    ),
    (
        "sample.d.ts",
        include_str!("../../../../web/contract/0.3.0/sample.d.ts"),
    ),
    (
        "self.d.ts",
        include_str!("../../../../web/contract/0.3.0/self.d.ts"),
    ),
    (
        "user.d.ts",
        include_str!("../../../../web/contract/0.3.0/user.d.ts"),
    ),
];

/// Clax's own contract, versioned apart: the root (`clax`) and each
/// capability, served at `/_clax/contract/<name>/<major>.<minor>/<name>.d.ts`.
/// `web/contract/versions.json` names the latest minor of each served
/// major; every earlier minor of that major is served too, its file
/// unchanged, as a page written against it reads it. Keys are the path
/// under `contract/`.
const VERSIONED_CONTRACT_FILES: &[(&str, &str)] = &[
    (
        "clax/1.0/clax.d.ts",
        include_str!("../../../../web/contract/clax/1.0/clax.d.ts"),
    ),
    (
        "clax/1.1/clax.d.ts",
        include_str!("../../../../web/contract/clax/1.1/clax.d.ts"),
    ),
    (
        "artifact/1.0/artifact.d.ts",
        include_str!("../../../../web/contract/artifact/1.0/artifact.d.ts"),
    ),
    (
        "assets/1.0/assets.d.ts",
        include_str!("../../../../web/contract/assets/1.0/assets.d.ts"),
    ),
    (
        "camera/1.0/camera.d.ts",
        include_str!("../../../../web/contract/camera/1.0/camera.d.ts"),
    ),
    (
        "comments/1.0/comments.d.ts",
        include_str!("../../../../web/contract/comments/1.0/comments.d.ts"),
    ),
    (
        "db/1.0/db.d.ts",
        include_str!("../../../../web/contract/db/1.0/db.d.ts"),
    ),
    (
        "downloads/1.0/downloads.d.ts",
        include_str!("../../../../web/contract/downloads/1.0/downloads.d.ts"),
    ),
    (
        "file/1.0/file.d.ts",
        include_str!("../../../../web/contract/file/1.0/file.d.ts"),
    ),
    (
        "home/1.0/home.d.ts",
        include_str!("../../../../web/contract/home/1.0/home.d.ts"),
    ),
    (
        "location/1.0/location.d.ts",
        include_str!("../../../../web/contract/location/1.0/location.d.ts"),
    ),
    (
        "net/1.0/net.d.ts",
        include_str!("../../../../web/contract/net/1.0/net.d.ts"),
    ),
    (
        "notify/1.0/notify.d.ts",
        include_str!("../../../../web/contract/notify/1.0/notify.d.ts"),
    ),
    (
        "permissions/1.0/permissions.d.ts",
        include_str!("../../../../web/contract/permissions/1.0/permissions.d.ts"),
    ),
    (
        "room/1.0/room.d.ts",
        include_str!("../../../../web/contract/room/1.0/room.d.ts"),
    ),
    (
        "sample/1.0/sample.d.ts",
        include_str!("../../../../web/contract/sample/1.0/sample.d.ts"),
    ),
    (
        "share/1.0/share.d.ts",
        include_str!("../../../../web/contract/share/1.0/share.d.ts"),
    ),
    (
        "shell/1.0/shell.d.ts",
        include_str!("../../../../web/contract/shell/1.0/shell.d.ts"),
    ),
    (
        "user/1.0/user.d.ts",
        include_str!("../../../../web/contract/user/1.0/user.d.ts"),
    ),
];

/// `/_clax/<path>`. The bridge is immutable at its versioned URL and
/// revalidated at the bare one (both carry an `ETag`); the shell's bundles
/// and the bridge's lazy parts (`bridge/…`) have content-hashed names.
/// `contract/0.2.61/<name>.d.ts` is one of the runtime contract's type
/// definitions, `contract/0.3.0/<name>.d.ts` one of Clax's contract
/// version's, `contract/clax-extensions.d.ts` Clax's additions to them,
/// and `contract/<name>/<major>.<minor>/<name>.d.ts` one version of
/// Clax's root contract or of one capability's, as plain text.
pub async fn static_file(
    axum::extract::State(s): axum::extract::State<clax_http::state::AppState>,
    _d: clax_http::agent::DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
    RawQuery(query): RawQuery,
    req: HeaderMap,
) -> Result<Response, ApiError> {
    let path = path(p)?;
    let contract = if path == EXTENSIONS_PATH {
        Some(EXTENSIONS)
    } else if let Some((name, files)) = path
        .strip_prefix(CONTRACT_PREFIX)
        .map(|n| (n, CONTRACT_FILES))
        .or_else(|| {
            path.strip_prefix(CLAX_CONTRACT_PREFIX)
                .map(|n| (n, CLAX_CONTRACT_FILES))
        })
    {
        let (_, text) = files
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(ApiError::not_found)?;
        Some(*text)
    } else if let Some(name) = path.strip_prefix("contract/") {
        let (_, text) = VERSIONED_CONTRACT_FILES
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(ApiError::not_found)?;
        Some(*text)
    } else {
        None
    };
    if let Some(text) = contract {
        return Ok((
            [
                (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            text,
        )
            .into_response());
    }
    let file = format!("_clax/{path}");
    // Build files whose names start with a dot (a bundler's manifest) are
    // never served.
    let part = path.starts_with("bridge/");
    let hidden = path.split('/').any(|c| c.starts_with('.'));
    let Some(f) = (!hidden).then(|| s.web.get(&file)).flatten() else {
        return Ok(ApiError::not_found().into_response());
    };
    if let Some(ty) = embed_file(&path) {
        return Ok(embed_answer(ty, f.data.into_owned()));
    }
    let ct = if path.ends_with(".js") {
        "text/javascript".to_string()
    } else {
        mime_guess::from_path(&path)
            .first_or_octet_stream()
            .to_string()
    };
    if file == BRIDGE || file == TRANSPORT {
        let cc = versioned_cache_control(query.as_deref(), &short_hash(&f.sha256));
        return Ok(http_cache::tagged(&req, &f.data, cc, || {
            ([(header::CONTENT_TYPE, ct)], f.data.clone().into_owned()).into_response()
        }));
    }
    // The bridge's lazy parts: content-hashed ES modules that a page imports
    // from the host that served it the bridge, its own site's, so no other
    // origin reads them. A debug build's parts keep one name while `just
    // watch` rebuilds them, so there they are revalidated (with an `ETag`, a
    // `304`).
    if part {
        let cc = if cfg!(debug_assertions) {
            REVALIDATE
        } else {
            IMMUTABLE
        };
        return Ok(http_cache::tagged(&req, &f.data, cc, || {
            ([(header::CONTENT_TYPE, ct)], f.data.clone().into_owned()).into_response()
        }));
    }
    // The shell's bundles are named by a hash of their bytes. A debug build
    // reads them from disk, where a rebuild may replace them, so it revalidates.
    if path.starts_with("shell/") && hashed_name(&path) {
        let cc = if cfg!(debug_assertions) {
            REVALIDATE
        } else {
            IMMUTABLE
        };
        return Ok(http_cache::tagged(&req, &f.data, cc, || {
            ([(header::CONTENT_TYPE, ct)], f.data.clone().into_owned()).into_response()
        }));
    }
    Ok((
        [
            (header::CONTENT_TYPE, ct),
            (header::CACHE_CONTROL, "public, max-age=3600".to_string()),
        ],
        f.data.into_owned(),
    )
        .into_response())
}

/// The embeddable overlay's files under `/_clax/` (`overlay.js`, its ES
/// module `overlay.mjs`, and their type definitions `overlay.d.ts`), with
/// each one's content type: a deployer's page on any origin loads them,
/// so they are answered with `Access-Control-Allow-Origin: *` and never
/// with credentials. `None` for every other file.
pub fn embed_file(path: &str) -> Option<&'static str> {
    match path {
        "overlay.js" | "overlay.mjs" => Some("text/javascript"),
        "overlay.d.ts" => Some("text/plain; charset=utf-8"),
        _ => None,
    }
}

/// An embeddable overlay file's answer (`embed_file`): `body` as type
/// `ty`, cached for an hour, readable from any origin, not sniffed.
fn embed_answer(ty: &'static str, body: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, ty),
            (header::CACHE_CONTROL, "public, max-age=3600"),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

/// How [`static_file`] caches `/_clax/<path>` when another host serves the
/// web UI's files (a Worker's static assets): the `Cache-Control`. `None`
/// for the paths only the server answers: the bridge and the transport,
/// whose URLs are immutable only at the version they serve, and the
/// contract's type definitions, which are built in.
pub fn asset_cache(path: &str) -> Option<&'static str> {
    if path == "bridge.js" || path == "transport.js" || path.starts_with("contract/") {
        return None;
    }
    let fixed = if cfg!(debug_assertions) {
        REVALIDATE
    } else {
        IMMUTABLE
    };
    if path.starts_with("bridge/") || (path.starts_with("shell/") && hashed_name(path)) {
        return Some(fixed);
    }
    Some("public, max-age=3600")
}

/// Whether the file name ends in a bundler's content hash: `<name>-<8 of
/// [A-Za-z0-9_-]>.<ext>`.
fn hashed_name(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let Some((stem, _ext)) = file.rsplit_once('.') else {
        return false;
    };
    stem.len() > 9
        && stem.is_char_boundary(stem.len() - 9)
        && stem[stem.len() - 9..].starts_with('-')
        && stem[stem.len() - 8..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_that_moved_into_settings_go_to_their_screens() {
        let at = |p, q| moved_to(p, q);
        assert_eq!(at("/people", None).as_deref(), Some("/settings/people"));
        assert_eq!(
            at("/people", Some("invite")).as_deref(),
            Some("/settings/people?invite=")
        );
        assert_eq!(at("/me", None).as_deref(), Some("/settings/claxbot"));
        assert_eq!(
            at("/audit", Some("kind=run")).as_deref(),
            Some("/settings/audit?kind=run")
        );
        assert_eq!(at("/admin", None).as_deref(), Some("/settings/roles"));
        assert_eq!(
            at("/admin", Some("tab=people")).as_deref(),
            Some("/settings/roles")
        );
        assert_eq!(
            at("/admin", Some("tab=web&x=1")).as_deref(),
            Some("/settings/web?x=1")
        );
        assert_eq!(
            at("/admin", Some("tab=nope")).as_deref(),
            Some("/settings/roles")
        );
        assert_eq!(at("/settings", None), None);
    }

    #[tokio::test]
    async fn a_failed_or_slow_bootstrap_is_left_out() {
        let ok = boot::Injected {
            boot: "{}".into(),
            frame: None,
            title: "t".into(),
        };
        let limit = std::time::Duration::from_millis(20);
        assert!(within(limit, async { Ok(Some(ok)) }).await.is_some());
        assert!(
            within(limit, async { Err(ApiError::not_found()) })
                .await
                .is_none()
        );
        assert!(
            within(limit, std::future::pending()).await.is_none(),
            "a store slower than the limit"
        );
    }

    #[test]
    fn hashed_names_are_recognised() {
        assert!(hashed_name("shell/artifact-CbAhy43s.js"));
        assert!(hashed_name("shell/HaikuLine-Be2ioBd-.js"));
        assert!(hashed_name("shell/haiku-DXXqhL_5.json"));
        assert!(!hashed_name("shell/manifest.json"));
        assert!(!hashed_name("mark.svg"));
        assert!(!hashed_name("shell/x-short.js"));
    }

    #[test]
    fn every_contract_file_is_built_in() {
        for (version, files) in [("0.2.61", CONTRACT_FILES), ("0.3.0", CLAX_CONTRACT_FILES)] {
            let dir = format!(
                "{}/../../web/contract/{version}",
                env!("CARGO_MANIFEST_DIR")
            );
            let mut on_disk: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| n.ends_with(".d.ts"))
                .collect();
            on_disk.sort();
            let built: Vec<String> = files.iter().map(|(n, _)| n.to_string()).collect();
            assert_eq!(built, on_disk, "{version}");
        }
    }

    /// The versioned contract files served are exactly what
    /// `web/contract/versions.json` names: each listed `<major>.<minor>`
    /// and every earlier minor of that major.
    #[test]
    fn the_versioned_contract_files_are_what_versions_json_names() {
        let json = include_str!("../../../../web/contract/versions.json");
        let versions: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_str(json).unwrap();
        let mut named = Vec::new();
        for (name, list) in &versions {
            for v in list {
                let (major, minor) = v.split_once('.').unwrap();
                for m in 0..=minor.parse::<u32>().unwrap() {
                    named.push(format!("{name}/{major}.{m}/{name}.d.ts"));
                }
            }
        }
        named.sort();
        let mut built: Vec<String> = VERSIONED_CONTRACT_FILES
            .iter()
            .map(|(n, _)| n.to_string())
            .collect();
        built.sort();
        assert_eq!(built, named);
    }

    /// SHA-256 of claude.ai's 0.2.61 files as shipped; Clax's additions go
    /// in `clax-extensions.d.ts`, never into these.
    const UPSTREAM_SHA256: &[(&str, &str)] = &[
        (
            "artifact.d.ts",
            "978bbdde2dadc7b7d888bd28987bef97a988a6c75b35c244ede518dd645e06a8",
        ),
        (
            "assets.d.ts",
            "160805f8e9906d3de0f75ae03236128735002ac8d47f0be2726356ddd30ba667",
        ),
        (
            "claude.d.ts",
            "54bfa849203cd184725473e365669e501612a826a13651c531d5d01c7ad8ae42",
        ),
        (
            "comments.d.ts",
            "09b354e492a1006e9f593843459975ab4ffa58902c646736b0d60ded4394520b",
        ),
        (
            "db.d.ts",
            "fd2989b7a812c9e925483dd217856cb13ac3515bd7597ab7e90825cd62105f97",
        ),
        (
            "downloads.d.ts",
            "5875d79313416c4a99e9ce0e5021083f15c2cb61e53b0ae482e34ca9883b3ad9",
        ),
        (
            "files.d.ts",
            "13b170a86bc9e98a61aecc419d1ab151ed1a29612d1068c3cc945258f542a48a",
        ),
        (
            "mcp.d.ts",
            "b508739a82a60199abf28ede69495b510bfd40c80ff123bf061aecf3defa3c7d",
        ),
        (
            "permissions.d.ts",
            "2152b995eba82f96e66e41ed9e4c8fda14a1e9eaa0b284289737cf99743fbdcc",
        ),
        (
            "room.d.ts",
            "2e846b4678eb852bc4030b8fea1e4b8d071c278e6a441c6f07fd6f9bfd092729",
        ),
        (
            "sample.d.ts",
            "aff7f58ecbe77359d179b9a103f4572dd40b98ada302e8c3fc8a4c8807fd256f",
        ),
        (
            "self.d.ts",
            "162ec5ebc98126b8a532348a2a6af9815f8cb667822105dce02748cb165e3515",
        ),
        (
            "user.d.ts",
            "ddb94ee7b94f02d932dbbf08f2ae96986a0d3aa248177407eb384e0fb467994e",
        ),
    ];

    #[test]
    fn the_contract_files_are_the_upstream_bytes() {
        use sha2::Digest;
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let got: Vec<(&str, String)> = CONTRACT_FILES
            .iter()
            .map(|(n, text)| (*n, hex(&sha2::Sha256::digest(text.as_bytes()))))
            .collect();
        let want: Vec<(&str, String)> = UPSTREAM_SHA256
            .iter()
            .map(|(n, h)| (*n, h.to_string()))
            .collect();
        assert_eq!(got, want);
        assert!(EXTENSIONS.contains("shell_input_recent"));
    }

    /// A served minor's file never changes once a later minor is served:
    /// root 1.0's bytes are those it shipped with, and `clax.pack` is root
    /// 1.1's alone.
    #[test]
    fn root_1_0_is_served_as_it_shipped() {
        use sha2::Digest;
        let text = VERSIONED_CONTRACT_FILES
            .iter()
            .find(|(n, _)| *n == "clax/1.0/clax.d.ts")
            .map(|(_, t)| *t)
            .unwrap();
        let hex: String = sha2::Sha256::digest(text.as_bytes())
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        assert_eq!(
            hex,
            "2ca66a6f847b585d6bbea2b69d00b1db375f89525496f6ab896496afcbaebd38"
        );
        assert!(!text.contains("pack("));
    }

    #[test]
    fn only_the_url_naming_the_served_bytes_is_immutable() {
        let served = "0123456789ab";
        let current = if cfg!(debug_assertions) {
            REVALIDATE
        } else {
            IMMUTABLE
        };
        assert_eq!(
            versioned_cache_control(Some("v=0123456789ab"), served),
            current
        );
        assert_eq!(
            versioned_cache_control(Some("x=1&v=0123456789ab"), served),
            current
        );
        assert_eq!(versioned_cache_control(None, served), REVALIDATE);
        assert_eq!(versioned_cache_control(Some(""), served), REVALIDATE);
        assert_eq!(
            versioned_cache_control(Some("v=ffffffffffff"), served),
            REVALIDATE
        );
        assert_eq!(short_hash(&[0xab; 32]), "abababababab");
    }

    #[test]
    fn another_host_never_serves_the_files_named_by_version() {
        assert_eq!(asset_cache("bridge.js"), None);
        assert_eq!(asset_cache("transport.js"), None);
        assert_eq!(asset_cache("mark.svg"), Some("public, max-age=3600"));
    }

    #[test]
    fn only_the_overlay_files_are_offered_to_other_origins_with_their_types() {
        assert_eq!(embed_file("overlay.js"), Some("text/javascript"));
        assert_eq!(embed_file("overlay.mjs"), Some("text/javascript"));
        assert_eq!(
            embed_file("overlay.d.ts"),
            Some("text/plain; charset=utf-8")
        );
        for other in [
            "bridge.js",
            "transport.js",
            "shell/a-12345678.js",
            "overlay.css",
            "x/overlay.js",
        ] {
            assert_eq!(embed_file(other), None, "{other}");
        }
        // The Worker serves them from its assets with their cache.
        assert_eq!(asset_cache("overlay.mjs"), Some("public, max-age=3600"));
    }
}
