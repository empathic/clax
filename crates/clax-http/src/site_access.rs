//! Who may read an artifact's site, decided on every request to its site
//! host ([`site_access_layer`]).
//!
//! - A site open to the world (`artifacts.site_access`) is read by anyone,
//!   as a [`SiteCaller::Visitor`], unless a site session names its holder.
//!   A visitor is known by the visitor cookie ([`VISITOR_COOKIE`], on
//!   `https` [`SECURE_VISITOR_COOKIE`]: host-only, `HttpOnly`, `Path=/`,
//!   a year; `SameSite=Lax`, or set for a frame `SameSite=None; Secure;
//!   Partitioned`), which the first navigation or `/_clax/api/`
//!   response without one sets: it holds a secret this daemon minted
//!   (anything else is replaced), from which [`visitor_id`] derives their
//!   ID.
//! - Every response the access decides carries no
//!   `Access-Control-Allow-Origin`, one that sets a cookie is `private,
//!   no-store`, a world visitor's revalidates on every request, and anyone
//!   else's is private to their browser; every site response carries
//!   the site's isolation headers ([`site_response_headers`]).
//! - Any other site needs the site cookie ([`SITE_COOKIE`], on `https`
//!   [`SECURE_SITE_COOKIE`]), naming a site session
//!   ([`clax_store::site_sessions`]) of this artifact whose holder may read
//!   it now ([`holder_reads`]): a share removed, a link turned off or a
//!   browser signed out refuses the very next request. A socket opened on
//!   it keeps [`SiteCredentials`] (the session ID's SHA-256, never the
//!   cookie) and is checked again by them ([`SiteCredentials::check`])
//!   whenever who may read changes (`clax_core::Event::Access`,
//!   `Event::SiteAccess`) and when its host reopens it; its messages renew
//!   the session as requests do (at most once every
//!   `clax_store::site_sessions::SITE_SESSION_RENEW_SECS`).
//! - Without one, a navigation (top-level, or of a frame) is sent to the
//!   public host's `/site-signin?host=<host>&next=<path>&state=<state>`, which makes a
//!   session when the browser may read the artifact (partitioned for a
//!   frame), except a frame that sends none of the site's cookies, which
//!   gets [`no_cookie_page`] (the browser keeps them from it, so that
//!   sign-in could not land), and a frame of the live root of a site that
//!   another clax may frame, which gets [`framed_signin_page`] (its sign-in
//!   runs in a tab and hands the code back, [`hand_back_page`]); anything
//!   else answers 401 `site_session_required`.
//!
//! The cookie is host-only, `HttpOnly` and `Path=/`, and lasts as long as
//! the browser's session; its session row lasts an hour from its last use.
//! Made for the shell's frame (a third-party context on a site domain of
//! its own) it is `SameSite=None; Secure; Partitioned`, keyed to the
//! shell's site; made for a top-level visit, `SameSite=Lax`.
//!
//! Every code is bound to a **state** the redeeming browser holds in a
//! cookie of the site host ([`STATE_COOKIE`], on `https`
//! [`SECURE_STATE_COOKIE`]: host-only, `Path=/`, ten minutes, shared by
//! the browser's handshakes, [`state_for`]): `/_clax/session` redeems a code
//! only beside it, so a code minted for one browser signs no other in. A
//! top-level handshake's state is set by the site's redirect to
//! `/site-signin`, which names it (`&state=`); a frame's by
//! `/_clax/session/start`, which hands it to the shell (`postMessage`) for
//! `POST /api/artifacts/<id>/site-code`.

use crate::error::ApiError;
use crate::host::SiteRequest;
use crate::hosted::{MemberRights, cookie_value};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use clax_core::ArtifactId;
use clax_core::rights::RightType;
use clax_store::site_sessions::Holder;
use serde::{Deserialize, Serialize};

/// The site cookie's name on an `http` site (a local daemon).
pub const SITE_COOKIE: &str = "clax_site";
/// The site cookie's name on an `https` site: the `__Host-` prefix keeps a
/// sibling host from setting one for this host.
pub const SECURE_SITE_COOKIE: &str = "__Host-clax_site";

/// The state cookie's name on an `http` site.
pub const STATE_COOKIE: &str = "clax_site_state";
/// The state cookie's name on an `https` site: the `__Host-` prefix makes
/// the browser refuse one with a `Domain` (or another path, or unsecured),
/// so a sibling site under the site domain cannot plant its own state in a
/// victim's browser (until the site domain is on the Public Suffix List
/// such a sibling is same-site).
pub const SECURE_STATE_COOKIE: &str = "__Host-clax_site_state";
/// The state cookie's path, as `__Host-` requires.
pub const STATE_PATH: &str = "/";
/// How long a handshake's state lasts.
pub const STATE_TTL_SECS: i64 = 600;
/// The longest `next` kept ([`safe_next`]).
pub const MAX_NEXT: usize = 2048;

/// The visitor cookie's name on an `http` site (a local daemon).
pub const VISITOR_COOKIE: &str = "clax_visitor";
/// The visitor cookie's name on an `https` site.
pub const SECURE_VISITOR_COOKIE: &str = "__Host-clax_visitor";
/// How long a visitor cookie lasts: a year.
pub const VISITOR_MAX_AGE_S: u64 = 365 * 24 * 60 * 60;

/// Who a site request reads as ([`site_access_layer`] inserts it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteCaller {
    /// A site session's holder, who may read the artifact.
    Holder(Holder),
    /// Anyone, on a site open to the world: their visitor ID
    /// ([`visitor_id`]), stable per browser and per site.
    Visitor(String),
}

/// The site session a request's [`SiteCaller::Holder`] was found by: its
/// ID's SHA-256 (lowercase hex). [`site_access_layer`] inserts it beside
/// the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteSessionHash(pub String);

/// What a socket opened on a site host keeps to check its caller again
/// (after a change to who may read, or when its host reopens it): a
/// holder's site session by its ID's SHA-256, never the cookie; a world
/// visitor's visitor ID.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteCredentials {
    Session(String),
    Visitor(String),
}

impl SiteCredentials {
    /// The credentials of a site request whose caller is `caller`, from
    /// its `extensions` ([`SiteSessionHash`]); `None` for a holder found by
    /// no site session.
    pub fn of(caller: &SiteCaller, extensions: &axum::http::Extensions) -> Option<SiteCredentials> {
        match caller {
            SiteCaller::Holder(_) => extensions
                .get::<SiteSessionHash>()
                .map(|h| SiteCredentials::Session(h.0.clone())),
            SiteCaller::Visitor(v) => Some(SiteCredentials::Visitor(v.clone())),
        }
    }

    /// Whether these are a world visitor's.
    pub fn visitor(&self) -> bool {
        matches!(self, SiteCredentials::Visitor(_))
    }

    /// Who these let in on artifact `aid`'s site now, as
    /// [`site_access_layer`] would decide a request: a site session that is
    /// live (renewed by this check) and whose holder reads `aid`
    /// ([`holder_reads`]); a visitor while the site is open to the world.
    /// `None` when they no longer let anyone in.
    ///
    /// # Errors
    /// The store's.
    pub fn check(
        &self,
        st: &clax_store::Store,
        hosted: bool,
        aid: &ArtifactId,
    ) -> clax_core::Result<Option<SiteCaller>> {
        match self {
            SiteCredentials::Session(hash) => Ok(match st.site_session_of_hash(hash, aid)? {
                Some(h) if holder_reads(st, hosted, &h, aid)? => Some(SiteCaller::Holder(h)),
                _ => None,
            }),
            SiteCredentials::Visitor(v) => Ok(st
                .site_open_to_world(aid)?
                .then(|| SiteCaller::Visitor(v.clone()))),
        }
    }
}

/// The visitor cookie's name: [`SECURE_VISITOR_COOKIE`] when `secure`, else
/// [`VISITOR_COOKIE`].
pub fn visitor_cookie_name(secure: bool) -> &'static str {
    if secure {
        SECURE_VISITOR_COOKIE
    } else {
        VISITOR_COOKIE
    }
}

/// `Set-Cookie` for visitor secret `value`: host-only, `Path=/`, `HttpOnly`,
/// for [`VISITOR_MAX_AGE_S`]; `SameSite=None; Secure; Partitioned` when
/// `partitioned` (a framed navigation's, [`framed`]: a frame is a
/// third-party context, the shell's or another site's, which keeps it its
/// own visitor in that partition), else `SameSite=Lax` (`Secure` when
/// `secure`), as [`site_cookie`] is.
pub fn visitor_cookie(secure: bool, partitioned: bool, value: &str) -> HeaderValue {
    let name = visitor_cookie_name(secure);
    let tail = if partitioned {
        "; Secure; SameSite=None; Partitioned"
    } else if secure {
        "; Secure; SameSite=Lax"
    } else {
        "; SameSite=Lax"
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; Max-Age={VISITOR_MAX_AGE_S}; HttpOnly{tail}"
    ))
    .expect("visitor secrets are header-safe")
}

/// What the visitor cookie's secret is keyed by ([`crate::hosted::keyed_mac`]).
const VISITOR_SECRET_LABEL: &str = "clax site visitor cookie";
/// What a visitor ID is keyed by.
const VISITOR_ID_LABEL: &str = "clax site visitor ID";

/// The keys a site's visitor secrets and visitor IDs are made with: those
/// [`crate::hosted::keyed_mac`] makes from the daemon token for
/// [`VISITOR_SECRET_LABEL`] and [`VISITOR_ID_LABEL`]
/// ([`crate::hosted::mac_key`]). A server that holds them and not the token
/// (a clax's own, `AppState::site_keys`) mints, takes and names visitors
/// byte for byte as the token's holder does; the token cannot be had back
/// from them. They cross as hex; `Debug` shows neither.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "KeysWire", into = "KeysWire")]
pub struct VisitorKeys {
    secret: [u8; 32],
    id: [u8; 32],
}

/// [`VisitorKeys`] as JSON carries them.
#[derive(Serialize, Deserialize)]
struct KeysWire {
    secret: String,
    id: String,
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl TryFrom<KeysWire> for VisitorKeys {
    type Error = &'static str;

    fn try_from(w: KeysWire) -> std::result::Result<Self, Self::Error> {
        match (hex32(&w.secret), hex32(&w.id)) {
            (Some(secret), Some(id)) => Ok(VisitorKeys { secret, id }),
            _ => Err("visitor keys are 64 hex digits each"),
        }
    }
}

impl From<VisitorKeys> for KeysWire {
    fn from(k: VisitorKeys) -> Self {
        KeysWire {
            secret: hex(&k.secret),
            id: hex(&k.id),
        }
    }
}

impl std::fmt::Debug for VisitorKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VisitorKeys(..)")
    }
}

impl VisitorKeys {
    /// The keys the daemon token `token` makes.
    pub fn of_token(token: &str) -> VisitorKeys {
        VisitorKeys {
            secret: crate::hosted::mac_key(token, VISITOR_SECRET_LABEL),
            id: crate::hosted::mac_key(token, VISITOR_ID_LABEL),
        }
    }
}

/// A new visitor secret: 22 base64url characters (16 random bytes), a
/// `.`, and their MAC under `keys`' secret key.
pub fn mint_visitor_secret(keys: &VisitorKeys) -> String {
    let nonce = clax_core::secret::token("").expose()[..22].to_string();
    let mac = crate::hosted::mac_with_key(&keys.secret, &nonce);
    format!("{nonce}.{mac}")
}

/// Whether `v` is a visitor secret minted under `keys`
/// ([`mint_visitor_secret`]): anything else, a value a client chose
/// among them, is no visitor's and is replaced.
pub fn visitor_secret_ok(keys: &VisitorKeys, v: &str) -> bool {
    let Some((nonce, mac)) = v.split_once('.') else {
        return false;
    };
    nonce.len() == 22
        && nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && clax_core::secret::constant_time_eq(
            mac.as_bytes(),
            crate::hosted::mac_with_key(&keys.secret, nonce).as_bytes(),
        )
}

/// The visitor ID visitor secret `secret` stands for on artifact `aid`'s
/// site: `v_` and 22 lowercase hex characters of a MAC of both under
/// `keys`' ID key. The cookie holds the secret, never
/// the ID, so an ID a page shows (a document's path, the room's presence)
/// cannot be replayed as a cookie, and one browser's IDs on two sites are
/// unrelated.
pub fn visitor_id(keys: &VisitorKeys, aid: &ArtifactId, secret: &str) -> String {
    let msg = format!("{secret} {}", aid.as_str());
    let mac = crate::hosted::mac_with_key(&keys.id, &msg);
    format!("v_{}", &mac[..22])
}

/// Who the access layer ([`site_access_layer`]) answered a site response
/// to, which it leaves on the response for [`site_response_headers`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteAnswer {
    /// The site is open to the world: its responses may be embedded
    /// elsewhere (`Cross-Origin-Resource-Policy: cross-origin`).
    pub world: bool,
    /// The answer is a world visitor's and may sit in a shared cache (never
    /// the page runtime's, `/_clax/api/`).
    pub public: bool,
}

/// A site response's caching and CORS headers, by who it was answered to:
/// it never carries `Access-Control-Allow-Origin`; one that
/// sets a cookie is `private, no-store`; a visitor's on a site open to the
/// world (`world_visitor`) is `public, no-cache`, a version's files and an
/// asset's `immutable` included, so a shared cache revalidates every one
/// and a site made private is refused on the next request;
/// anyone else's is private to their browser (`public` becomes `private`,
/// `no-cache` `private, no-cache`; `no-store` stays). A world visitor's
/// public answer varies by `Cookie`; the access layer never makes the page
/// runtime's (`/_clax/api/`) public.
fn cache_headers(h: &mut HeaderMap, world_visitor: bool) {
    h.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    if h.contains_key(header::SET_COOKIE) {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        return;
    }
    let cc = h
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let lower = cc.as_deref().unwrap_or("").to_ascii_lowercase();
    let directive = |d: &str| lower.split(',').any(|x| x.trim() == d);
    let next = if directive("no-store") || directive("private") {
        None
    } else if world_visitor {
        // Shared, but revalidated on every request: the site may be made
        // private at any moment, and a CDN may ignore `Vary: Cookie` (a
        // holder's cookie makes a request theirs).
        h.append(header::VARY, HeaderValue::from_static("Cookie"));
        Some("public, no-cache".to_string())
    } else {
        Some(match cc.as_deref() {
            Some(c) if lower.starts_with("public") => format!("private{}", &c["public".len()..]),
            Some(c) if !c.is_empty() => format!("private, {c}"),
            _ => "private".to_string(),
        })
    };
    if let Some(v) = next.and_then(|v| HeaderValue::from_str(&v).ok()) {
        h.insert(header::CACHE_CONTROL, v);
    }
}

/// Whether the site is served on `https` (the public origin is).
pub fn secure(s: &AppState) -> bool {
    s.hosted.as_ref().is_some_and(|h| h.secure)
}

/// The site cookie's name: [`SECURE_SITE_COOKIE`] when `secure`, else
/// [`SITE_COOKIE`].
pub fn site_cookie_name(secure: bool) -> &'static str {
    if secure {
        SECURE_SITE_COOKIE
    } else {
        SITE_COOKIE
    }
}

/// `Set-Cookie` for site session `value`: host-only, `Path=/`, `HttpOnly`,
/// lasting the browser's session; `SameSite=None; Secure; Partitioned`
/// when `partitioned` (the shell's frame), else `SameSite=Lax`, `Secure`
/// when `secure`.
pub fn site_cookie(secure: bool, partitioned: bool, value: &str) -> HeaderValue {
    let name = site_cookie_name(secure);
    let tail = if partitioned {
        "; Secure; SameSite=None; Partitioned"
    } else if secure {
        "; Secure; SameSite=Lax"
    } else {
        "; SameSite=Lax"
    };
    HeaderValue::from_str(&format!("{name}={value}; Path=/; HttpOnly{tail}"))
        .expect("site session IDs are header-safe")
}

/// The state cookie's name: [`SECURE_STATE_COOKIE`] when `secure`, else
/// [`STATE_COOKIE`].
pub fn state_cookie_name(secure: bool) -> &'static str {
    if secure {
        SECURE_STATE_COOKIE
    } else {
        STATE_COOKIE
    }
}

/// A new handshake state: 32 random bytes, base64url.
pub fn new_state() -> String {
    clax_core::secret::token("").expose().to_string()
}

/// The handshake state for a request with `headers`: the browser's own,
/// when its state cookie holds one ([`new_state`]'s form, 43 base64url
/// characters), else a new one. A browser's handshakes share their state,
/// so two of its tabs signing in at once never overwrite each other's (the
/// one cookie per host and partition holds one); a state is the browser's
/// alone either way, and each code it is bound to redeems once.
pub fn state_for(headers: &HeaderMap, secure: bool) -> String {
    state_in(headers, secure)
        .filter(|v| {
            v.len() == 43
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .unwrap_or_else(new_state)
}

/// `Set-Cookie` for handshake state `value` (empty with `max_age` 0 clears
/// it): host-only, `Path=/`, `HttpOnly`, partitioned as the site cookie
/// it leads to.
fn state_cookie_with(secure: bool, partitioned: bool, value: &str, max_age: i64) -> HeaderValue {
    let name = state_cookie_name(secure);
    let tail = if partitioned {
        "; Secure; SameSite=None; Partitioned"
    } else if secure {
        "; Secure; SameSite=Lax"
    } else {
        "; SameSite=Lax"
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path={STATE_PATH}; Max-Age={max_age}; HttpOnly{tail}"
    ))
    .expect("states are header-safe")
}

/// `Set-Cookie` for handshake state `value`, good for [`STATE_TTL_SECS`].
pub fn state_cookie(secure: bool, partitioned: bool, value: &str) -> HeaderValue {
    state_cookie_with(secure, partitioned, value, STATE_TTL_SECS)
}

/// The state cookie of `headers` ([`state_cookie_name`]): one cookie of
/// that very name, or `None` (on `https`, a `clax_site_state` or
/// `__Secure-clax_site_state` a sibling host could set counts for nothing).
pub fn state_in(headers: &HeaderMap, secure: bool) -> Option<String> {
    cookie_value(headers, state_cookie_name(secure)).filter(|v| !v.is_empty())
}

/// `Set-Cookie` that clears the state cookie.
pub fn clear_state_cookie(secure: bool, partitioned: bool) -> HeaderValue {
    state_cookie_with(secure, partitioned, "", 0)
}

/// Whether `holder` may read artifact `aid` now, as `GET
/// /api/artifacts/<id>` decides for them: the owner always on a local
/// daemon; on a hosted one (`hosted`) the owner, and anywhere a person, by
/// their scope ([`MemberRights::allows_at`]: within their reach their
/// rights, beyond it the shares they hold, then the artifact's link), so
/// on a hosted daemon the owner reads another person's artifact only as
/// one shared with them or open by its link; a guest and a link viewer
/// while it is shared by link. No one reads one that is deleted, that does not
/// exist, or whose maker is revoked.
///
/// # Errors
/// The store's.
pub fn holder_reads(
    st: &clax_store::Store,
    hosted: bool,
    holder: &Holder,
    aid: &ArtifactId,
) -> clax_core::Result<bool> {
    if st.get_artifact(aid)?.is_none() {
        return Ok(false);
    }
    match holder {
        Holder::Owner if !hosted => Ok(true),
        Holder::Owner => {
            MemberRights::owner(st)?.allows_at(st, (RightType::Artifacts, "read"), aid.as_str())
        }
        Holder::Person(pid) => {
            let member = match MemberRights::of_person(st, pid) {
                Ok(m) => m,
                Err(clax_core::CoreError::NotFound | clax_core::CoreError::Invalid { .. }) => {
                    return Ok(false);
                }
                Err(e) => return Err(e),
            };
            member.allows_at(st, (RightType::Artifacts, "read"), aid.as_str())
        }
        Holder::Guest(_) | Holder::Link => Ok(st.link_access(aid.as_str())?.is_some()),
    }
}

/// The public origin: hosted mode's, else the local daemon's browser base
/// (`http://localhost:7480`).
pub fn public_origin(s: &AppState) -> String {
    match &s.hosted {
        Some(h) => h.origin.clone(),
        None => s.browser_base.trim_end_matches('/').to_string(),
    }
}

/// The origins of the shell that frames the pages of the site whose `Host`
/// is `host`: a hosted daemon's public origin; on a local daemon the
/// shell's loopback names `localhost` and `127.0.0.1` at the
/// `Host`'s port (CSP names no IPv6 literal, so a shell at `[::1]` frames
/// no site); and in an app that embeds the core, the app's shell origin
/// too ([`crate::state::EmbedOrigins::shell`]).
pub fn shell_origins(s: &AppState, host: &str) -> Vec<String> {
    shell_origins_of(hosted_origin(s), embed_shell(s), host)
}

/// The shell origin of an app that embeds the core, when one does.
fn embed_shell(s: &AppState) -> Option<&str> {
    s.embed.as_ref().map(|e| e.shell.as_str())
}

/// The shell origin a site page's bridge talks to: an embedding app's
/// shell, else [`public_origin`].
pub fn bridge_shell(s: &AppState) -> String {
    match &s.embed {
        Some(e) => e.shell.clone(),
        None => public_origin(s),
    }
}

/// The public origin of a hosted daemon, `None` on a local one.
fn hosted_origin(s: &AppState) -> Option<&str> {
    s.hosted.as_ref().map(|h| h.origin.as_str())
}

/// [`shell_origins`] from the hosted public origin (`None` on a local
/// daemon) and an embedding app's shell origin.
fn shell_origins_of(hosted: Option<&str>, embed: Option<&str>, host: &str) -> Vec<String> {
    let mut out: Vec<String> = if let Some(origin) = hosted {
        vec![origin.to_string()]
    } else {
        let port = host
            .rsplit_once(':')
            .filter(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .map(|(_, p)| format!(":{p}"))
            .unwrap_or_default();
        ["localhost", "127.0.0.1"]
            .iter()
            .map(|n| format!("http://{n}{port}"))
            .collect()
    };
    if let Some(e) = embed
        && !out.iter().any(|o| o == e)
    {
        out.push(e.to_string());
    }
    out
}

/// Who frames the site whose `Host` is `host`, and where every artifact's
/// site is served, for [`crate::content_policy::site_policy`]: the shell's
/// origins ([`shell_origins`]) and the scheme, site domain and port of a
/// site origin as [`site_origin`] makes it (an embedding app's content
/// scheme and domain with no port; else the public origin's scheme, the
/// site domain and the `Host`'s port).
pub fn site_framing(s: &AppState, host: &str) -> crate::content_policy::SiteFraming {
    let shells = shell_origins(s, host);
    if let Some((scheme, domain)) = s.embed.as_ref().and_then(|e| e.site_hosts()) {
        return crate::content_policy::SiteFraming {
            shells,
            scheme: scheme.to_string(),
            domain: domain.to_string(),
            port: None,
        };
    }
    crate::content_policy::SiteFraming {
        shells,
        scheme: if secure(s) { "https" } else { "http" }.to_string(),
        domain: s.sites().domain().to_string(),
        port: host.rsplit_once(':').and_then(|(_, p)| p.parse().ok()),
    }
}

/// [`site_framing`] at this instance's own address ([`public_origin`]),
/// for what is told of a version's pages without a site's request
/// ([`clax_core::framing::Framing`]).
pub fn instance_framing(s: &AppState) -> crate::content_policy::SiteFraming {
    let origin = public_origin(s);
    let host = origin.split_once("://").map_or(&*origin, |(_, h)| h);
    site_framing(s, host)
}

/// `max-age` of `Strict-Transport-Security` on an `https` site: a year.
pub const HSTS: &str = "max-age=31536000; includeSubDomains";

/// `Cross-Origin-Resource-Policy`, which `http` names no constant for.
pub const CORP: axum::http::HeaderName =
    axum::http::HeaderName::from_static("cross-origin-resource-policy");

/// The headers of a response of the site whose `Host` is `host`, in one
/// place (the site layer, [`crate::host::site_layer`], sets them on every
/// one, an error's included): `Referrer-Policy: no-referrer`,
/// `X-Content-Type-Options: nosniff`, `Cross-Origin-Resource-Policy:
/// same-origin` unless the response named one (`cross-origin` on a site
/// open to the world), `Strict-Transport-Security` ([`HSTS`]) on `https`,
/// and, unless a content route set the response's policy itself
/// ([`ContentPolicySet`](crate::content_policy::ContentPolicySet)), the
/// lockdown `Content-Security-Policy` after `frame-ancestors 'self'` and
/// the shell's origins ([`crate::content_policy::site_policy`] of
/// [`PolicyFor::Other`](crate::content_policy::PolicyFor::Other)), beside
/// any policy the response has (policies only narrow): a 404, a redirect, `/_clax/…` or a refusal
/// a page frames or opens is held to the page's own rules. A response the
/// access layer decided ([`SiteAnswer`]) also takes its caching and CORS
/// headers by who it was answered to (see [`SiteAnswer`] and the module
/// docs).
pub fn site_response_headers(s: &AppState, host: &str, res: &mut Response) {
    let answer = res.extensions().get::<SiteAnswer>().copied();
    let set = res
        .extensions()
        .get::<crate::content_policy::ContentPolicySet>()
        .is_some();
    site_headers(
        SitePolicy {
            hosted: hosted_origin(s),
            embed: embed_shell(s),
            secure: secure(s),
            policy_set: set,
        },
        host,
        answer,
        res.headers_mut(),
    );
}

/// Who frames a site's pages and what its responses carry, for
/// [`site_headers`]: a hosted daemon's public origin (`None` on a local
/// one), an embedding app's shell origin, whether sites are served on
/// `https`, and whether the response's route set its own policy.
#[derive(Clone, Copy, Debug, Default)]
pub struct SitePolicy<'a> {
    pub hosted: Option<&'a str>,
    pub embed: Option<&'a str>,
    pub secure: bool,
    pub policy_set: bool,
}

/// [`site_response_headers`] on response headers `h`, for a server that
/// holds no [`AppState`] (a Worker serving the UI's files from its static
/// assets): `p` says who frames the site and how it is served, `answer`
/// what the access layer decided, if it decided the response.
pub fn site_headers(p: SitePolicy<'_>, host: &str, answer: Option<SiteAnswer>, h: &mut HeaderMap) {
    let SitePolicy {
        hosted,
        embed,
        secure,
        policy_set,
    } = p;
    if let Some(a) = answer {
        cache_headers(h, a.public);
        if a.world {
            h.insert(CORP, HeaderValue::from_static("cross-origin"));
        }
    }
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if !h.contains_key(CORP) {
        h.insert(CORP, HeaderValue::from_static("same-origin"));
    }
    if secure {
        h.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static(HSTS),
        );
    }
    if policy_set {
        return;
    }
    // Any other response of the site: the policy names no artifact's site,
    // so none of its domain is needed.
    let framing = crate::content_policy::SiteFraming {
        shells: shell_origins_of(hosted, embed, host),
        scheme: String::new(),
        domain: String::new(),
        port: None,
    };
    if let Ok(v) = HeaderValue::from_str(&crate::content_policy::site_policy(
        &framing,
        &serde_json::Value::Null,
        clax_store::site_sessions::ContentSecurityPolicy::SelfOnly,
        crate::content_policy::PolicyFor::Other,
    )) {
        h.append(header::CONTENT_SECURITY_POLICY, v);
    }
}

/// Artifact `aid`'s site origin for a request whose `Host` is `host`
/// (the public host's or a site host's): the public origin's scheme, and
/// the `Host`'s port unless it is the scheme's default.
pub fn site_origin(s: &AppState, aid: &ArtifactId, host: &str) -> String {
    // In an app that embeds the core, the app's content origin, which its
    // core serves the site on.
    if let Some((scheme, domain)) = s.embed.as_ref().and_then(|e| e.site_hosts()) {
        return format!("{scheme}://{}.{domain}", aid.as_str());
    }
    let port = host.rsplit_once(':').and_then(|(_, p)| p.parse().ok());
    let scheme = if secure(s) { "https" } else { "http" };
    s.sites().origin(aid, scheme, port)
}

/// `next` as a path on the site's own host: one of at most [`MAX_NEXT`]
/// bytes that starts with a single `/` and holds no backslash or control
/// character; anything else is `/`.
pub fn safe_next(next: &str) -> String {
    let ok = next.len() <= MAX_NEXT
        && next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(char::is_control);
    if ok { next.to_string() } else { "/".into() }
}

/// Whether `req` is a navigation of a document, top-level or framed: a
/// `GET` with `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`,
/// `iframe` or `frame`, or one that accepts `text/html` and names no
/// subresource as its destination (no `Sec-Fetch-Dest`, or `empty`), as a
/// client that is not a browser sends (Node's `fetch` says `cors`).
fn navigation(method: &Method, headers: &HeaderMap) -> bool {
    if method != Method::GET && method != Method::HEAD {
        return false;
    }
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let dest = h("sec-fetch-dest");
    if h("sec-fetch-mode") == Some("navigate") {
        return dest.is_none_or(|d| matches!(d, "document" | "iframe" | "frame"));
    }
    dest.is_none_or(|d| d == "empty") && h("accept").is_some_and(|a| a.contains("text/html"))
}

/// Whether `headers` are a framed navigation's (`Sec-Fetch-Dest: iframe` or
/// `frame`): a site session made for it is partitioned, a frame being a
/// third-party context on a site domain of its own.
pub fn framed(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-dest")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|d| d == "iframe" || d == "frame")
}

/// The public host's sign-in for site `host` that returns to `next`, for
/// the handshake whose state is `state`.
pub fn signin_url(s: &AppState, host: &str, next: &str, state: &str) -> String {
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("host", host)
        .append_pair("next", next)
        .append_pair("state", state)
        .finish();
    format!("{}/site-signin?{q}", public_origin(s))
}

/// A site's 302 to the public host's `/site-signin` for `next`: the
/// handshake's state ([`state_for`]), set in the state cookie (partitioned for a frame,
/// `headers` being a framed navigation's) and named in the address.
pub fn signin_redirect(s: &AppState, headers: &HeaderMap, next: &str) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let state = state_for(headers, secure(s));
    let to = signin_url(s, host, next, &state);
    let mut res = (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::SET_COOKIE,
        state_cookie(secure(s), framed(headers), &state),
    );
    res
}

/// Whether `headers` are a framed request's that carries none of the site's
/// cookies (its site cookie, its state cookie): the browser keeps them
/// from the frame, as one that refuses a third-party context's cookies,
/// partitioned or not, does. Every framed handshake sets the state cookie
/// first (`/_clax/session/start`) and a redemption the site cookie, so a
/// frame whose browser keeps cookies sends one of them.
pub fn cookieless_frame(s: &AppState, headers: &HeaderMap) -> bool {
    let secure = secure(s);
    framed(headers)
        && cookie_value(headers, site_cookie_name(secure)).is_none()
        && state_in(headers, secure).is_none()
}

/// How a site sends a navigation without a session on to sign in for
/// `next`: [`signin_redirect`], or for a frame without the site's cookies
/// ([`cookieless_frame`]), where that sign-in could not land,
/// [`no_cookie_page`]. A framed navigation of a private site's live root
/// that another clax may frame takes [`framed_signin`] first.
pub fn signin(s: &AppState, headers: &HeaderMap, next: &str) -> Response {
    if cookieless_frame(s, headers) {
        no_cookie_page(s, headers)
    } else {
        signin_redirect(s, headers, next)
    }
}

/// The query parameter of the public host's `/site-signin` that says its
/// code is for the framed sign-in page ([`framed_signin_page`]):
/// `frame=1`. The code is then partitioned and handed to
/// [`HAND_BACK_PATH`] in place of `/_clax/session`.
pub const FRAME_SIGNIN_PARAM: &str = "frame";

/// The site path of the hand-back page ([`hand_back_page`]):
/// `/_clax/session/hand-back?code=<code>&next=<path>`.
pub const HAND_BACK_PATH: &str = "/_clax/session/hand-back";

/// The query parameter, with the value [`FRAMED_REDEEM_VALUE`], by which
/// the framed sign-in page's redemption names itself:
/// `/_clax/session?code=&next=&signin=frame`. A code that does not redeem
/// there lands back on the framed sign-in page ([`framed_signin`]); without
/// it a failed redemption takes [`signin`], as the shell's own handshake
/// (begun at `/_clax/session/start`) always has. It grants nothing: with
/// it, a frame gets only the page a framed navigation of the live root
/// without a session already gets; without it, only what a framed
/// navigation of any other path without a session already gets.
pub const FRAMED_REDEEM_PARAM: &str = "signin";

/// The value of [`FRAMED_REDEEM_PARAM`]: `frame`.
pub const FRAMED_REDEEM_VALUE: &str = "frame";

/// The message the framed sign-in page answers the hand-back page's code
/// with, to the hand-back window and its own origin alone; the hand-back
/// page closes only on it ([`hand_back_page`]).
pub const CODE_TAKEN: &str = "clax:site-code-taken";

/// The longest site code the hand-back page relays.
const MAX_CODE: usize = 128;

/// `s` escaped for HTML text and attribute values.
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `v` as JSON inside a script element: no `<` may close it.
fn script_json(v: &serde_json::Value) -> String {
    v.to_string().replace('<', "\\u003c")
}

/// What brings a frame to the framed sign-in page ([`framed_signin`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramedSigninAfter {
    /// A navigation of the live root that found no site session.
    Navigation,
    /// The framed sign-in page's own redemption
    /// (`/_clax/session?…&signin=frame`, [`FRAMED_REDEEM_PARAM`]) of a code
    /// that did not redeem.
    Redemption,
}

/// The framed sign-in page for a navigation of `next` on artifact `aid`'s
/// site that found no site session, when it is one
/// ([`framed_signin_page`]): `headers` are a framed navigation's
/// ([`framed`]), `next`'s path is the live root's (not under `/_clax/`),
/// the artifact is no live page, its site is not open to the world, and
/// its active `frame.share` is not empty, so a clax other than the shell may
/// frame it. `None` for any other (and when the store cannot say): the
/// navigation goes on to [`signin`].
///
/// After a failed [`FramedSigninAfter::Redemption`] in a frame that sent
/// none of the site's cookies ([`cookieless_frame`]), the page the frame
/// had set its state cookie with, the browser did not keep that cookie: a
/// sign-in in the frame cannot land, so the page says so and offers only
/// **Open in a tab** ([`framed_signin_page`], `keeps_cookies` false).
pub async fn framed_signin(
    s: &AppState,
    headers: &HeaderMap,
    aid: &ArtifactId,
    next: &str,
    after: FramedSigninAfter,
) -> Option<Response> {
    let path = next.split(['?', '#']).next().unwrap_or("/");
    if !framed(headers) || path.starts_with("/_clax/") || s.live_ids.contains(aid.as_str()) {
        return None;
    }
    let lookup = aid.clone();
    let (world, row) = s
        .store_call(move |st| {
            st.get_artifact(&lookup)?
                .ok_or(clax_core::CoreError::NotFound)?;
            Ok((st.site_open_to_world(&lookup)?, st.site_policy(&lookup)?))
        })
        .await
        .ok()?;
    if world
        || clax_core::frame::frame_share(&row.capabilities) == clax_core::frame::FrameShare::None
    {
        return None;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let ancestors = crate::content_policy::frame_ancestors(
        &site_framing(s, host),
        &row.capabilities,
        crate::content_policy::PolicyFor::LiveRoot,
    );
    let keeps_cookies = !(after == FramedSigninAfter::Redemption && cookieless_frame(s, headers));
    Some(framed_signin_page(
        s,
        headers,
        aid,
        next,
        &ancestors,
        keeps_cookies,
    ))
}

/// Where the framed sign-in page's **Open in a tab** leads for `next` on
/// artifact `aid`'s site: on a hosted Clax `next` itself, the site
/// top-level, where the public origin's sign-in decides; on a local daemon
/// the public origin's `/a/<ID>`, the clax in the shell, which signs its
/// own frame in with the proof the browser keeps (a top-level navigation
/// of the site would be sent to `/site-signin`, which the local gate
/// refuses for want of that proof).
fn open_in_a_tab(s: &AppState, aid: &ArtifactId, next: &str) -> String {
    if s.hosted.is_some() {
        next.to_string()
    } else {
        format!("{}/a/{}", public_origin(s), aid.as_str())
    }
}

/// The page a frame of a private site's live root gets without a site
/// session, when a clax other than the shell may frame it
/// ([`framed_signin`]): a **Sign in to view** button and an **Open in a
/// tab** link (top-level, `target="_blank"`, `rel="noopener"`: `next` on a
/// hosted Clax, the public origin's `/a/<ID>` on a local daemon,
/// [`open_in_a_tab`]). When the tab the button opens is blocked
/// (`window.open` answers `null`) the page says so and points to the link.
///
/// With `keeps_cookies` false (a browser that did not keep this frame's
/// state cookie, [`framed_signin`]) it has no button and sets no state: it
/// says this browser does not keep this frame's sign-in, and offers the
/// link alone.
///
/// It sets the handshake's state ([`state_for`]) in the partitioned state
/// cookie. The button opens (`window.open`, a click) the public host's
/// `/site-signin` for `next` with that state and `frame=1`
/// ([`FRAME_SIGNIN_PARAM`]), top-level in a new tab, where the browser's own
/// session on the public host decides; its code ends on [`HAND_BACK_PATH`],
/// which posts it back to this window. The page takes `{"type":
/// "clax:site-code", code, next}` only from the window it opened and its
/// own origin, answers that window `{"type": "clax:site-code-taken"}`
/// ([`CODE_TAKEN`]) at its own origin, and goes on to
/// `/_clax/session?code=&next=&signin=frame` ([`FRAMED_REDEEM_PARAM`]),
/// which redeems the code beside this frame's partitioned state cookie; a
/// code that does not redeem lands back here.
///
/// Its `Content-Security-Policy` is `default-src 'none'`, its own script
/// and style (a nonce), `base-uri 'none'`, `form-action 'none'`, and the
/// live root's `frame-ancestors` (`ancestors`): the shell and the claxen
/// the active `frame.share` names may frame it, nobody else. It is
/// `no-store` and says nothing of the artifact. In a frame that sends none
/// of the site's cookies ([`cookieless_frame`]) it also does what
/// [`no_cookie_page`] does for the shell's frame.
pub fn framed_signin_page(
    s: &AppState,
    headers: &HeaderMap,
    aid: &ArtifactId,
    next: &str,
    ancestors: &str,
    keeps_cookies: bool,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let secure = secure(s);
    let nonce = new_state();
    let shell = if cookieless_frame(s, headers) {
        no_cookie_script(&shell_origins(s, host))
    } else {
        String::new()
    };
    let link = format!(
        "<p><a href=\"{}\" target=\"_blank\" rel=\"noopener\">Open in a tab</a></p>",
        escape_html(&open_in_a_tab(s, aid, next))
    );
    let style = format!(
        "<style nonce=\"{nonce}\">:root{{color-scheme:light dark}}body{{margin:0;min-height:100vh;display:grid;place-content:center;gap:12px;\
font:15px/1.4 system-ui,sans-serif;text-align:center;background:Canvas;color:CanvasText}}\
button{{font:inherit;padding:8px 16px;border-radius:8px;border:1px solid;cursor:pointer}}</style>"
    );
    let head = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Sign in</title>";
    let state = keeps_cookies.then(|| state_for(headers, secure));
    let html = match &state {
        None => {
            let script = if shell.is_empty() {
                String::new()
            } else {
                format!("<script nonce=\"{nonce}\">{shell}</script>")
            };
            format!(
                "{head}{style}<body><p>This browser does not keep this frame's sign-in.</p>{link}{script}"
            )
        }
        Some(state) => {
            let signin = format!(
                "{}&{FRAME_SIGNIN_PARAM}=1",
                signin_url(s, host, next, state)
            );
            format!(
                "{head}{style}\
<body><p>Sign in to see this page here.</p><p><button type=\"button\" id=\"signin\">Sign in to view</button></p>\
<p id=\"blocked\" hidden>This browser blocked the sign-in tab: open the page in a tab instead.</p>{link}\
<script nonce=\"{nonce}\">{shell}const U={signin_js},N={next_js};let w=null;\
document.getElementById(\"signin\").addEventListener(\"click\",()=>{{w=open(U,\"_blank\");if(!w)document.getElementById(\"blocked\").hidden=!1}});\
addEventListener(\"message\",e=>{{const m=e.data;\
if(!w||e.source!==w||e.origin!==location.origin||!m||m.type!==\"clax:site-code\"||typeof m.code!==\"string\")return;\
e.source.postMessage({{type:{taken}}},location.origin);\
location.replace(\"/_clax/session?\"+new URLSearchParams({{code:m.code,next:typeof m.next===\"string\"?m.next:N,{marker}:{marker_value}}}))}});</script>",
                taken = script_json(&serde_json::json!(CODE_TAKEN)),
                marker = FRAMED_REDEEM_PARAM,
                marker_value = script_json(&serde_json::json!(FRAMED_REDEEM_VALUE)),
                signin_js = script_json(&serde_json::json!(signin)),
                next_js = script_json(&serde_json::json!(next)),
            )
        }
    };
    let mut res = axum::response::Html(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
         base-uri 'none'; form-action 'none'; {ancestors}"
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    if let Some(state) = &state {
        h.insert(header::SET_COOKIE, state_cookie(secure, true, state));
    }
    res.extensions_mut()
        .insert(crate::content_policy::ContentPolicySet);
    res
}

/// The hand-back page (`GET` [`HAND_BACK_PATH`]`?code=&next=`): where the
/// public host's `/site-signin` with `frame=1` sends a code, top-level in
/// the tab the framed sign-in page opened ([`framed_signin_page`]). It
/// takes the code out of its address and posts `{"type": "clax:site-code",
/// code, next}` to `window.opener` with its own origin as the target (a
/// window of any other origin gets nothing). It closes only when that
/// opener answers `{"type": "clax:site-code-taken"}` ([`CODE_TAKEN`]) from
/// its own origin; otherwise (no opener, an opener of another origin, or a
/// code that is not a code's form, which is relayed to no one) it stays,
/// saying the sign-in is done and to return to the page. So whether the
/// tab closes tells a window of another origin nothing about who may read
/// the artifact.
///
/// Its `Content-Security-Policy` is `default-src 'none'`, its own script
/// and style (a nonce), `base-uri 'none'`, `form-action 'none'` and
/// `frame-ancestors 'none'`; it is `no-store` and `Referrer-Policy:
/// no-referrer` (the code is in its address), and loads nothing.
pub fn hand_back_page(code: &str, next: &str) -> Response {
    let next = safe_next(next);
    let code_ok = !code.is_empty()
        && code.len() <= MAX_CODE
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let nonce = new_state();
    let relay = if code_ok {
        format!(
            "if(opener){{addEventListener(\"message\",e=>{{if(e.source===opener&&e.origin===location.origin&&e.data&&e.data.type==={})close()}});\
opener.postMessage({},location.origin)}}",
            script_json(&serde_json::json!(CODE_TAKEN)),
            script_json(&serde_json::json!({"type": "clax:site-code", "code": code, "next": next}))
        )
    } else {
        String::new()
    };
    let html = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Signed in</title>\
<style nonce=\"{nonce}\">:root{{color-scheme:light dark}}body{{margin:0;min-height:100vh;display:grid;place-content:center;\
font:15px/1.4 system-ui,sans-serif;text-align:center;background:Canvas;color:CanvasText}}</style>\
<body><p>Sign-in done. Return to the page you came from.</p>\
<script nonce=\"{nonce}\">history.replaceState(null,\"\",location.pathname);{relay}</script>"
    );
    let mut res = axum::response::Html(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    res.extensions_mut()
        .insert(crate::content_policy::ContentPolicySet);
    res
}

/// The script of [`no_cookie_page`] for the shell origins `shells`.
fn no_cookie_script(shells: &[String]) -> String {
    let list = script_json(&serde_json::json!(shells));
    format!(
        "const S={list};\
addEventListener(\"message\",e=>{{if(e.source!==parent||!S.includes(e.origin)||!e.data||e.data.type!==\"clax:storage-access\")return;\
Promise.resolve(document.requestStorageAccess?.()).then(()=>!!document.requestStorageAccess,()=>!1)\
.then(g=>parent.postMessage({{type:\"clax:storage-access\",granted:g}},e.origin))}});\
for(const o of S)parent.postMessage({{type:\"clax:no-cookie\"}},o);"
    )
}

/// The document a frame without the site's cookies gets
/// ([`cookieless_frame`]): it tells the shell's origins alone
/// (`postMessage` of `{"type": "clax:no-cookie"}`, [`shell_origins`]) and
/// answers the shell's `{"type": "clax:storage-access"}` with
/// `document.requestStorageAccess()`'s outcome (`{"type":
/// "clax:storage-access", "granted"}`), to the shell's window and origin
/// alone. It runs only its own script (a nonce), only the shell may frame
/// it, and it says nothing of the artifact.
pub fn no_cookie_page(s: &AppState, headers: &HeaderMap) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let shells = shell_origins(s, host);
    let nonce = new_state();
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><script nonce=\"{nonce}\">{}</script>",
        no_cookie_script(&shells)
    );
    let mut res = axum::response::Html(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; frame-ancestors {}",
        shells.join(" ")
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    res
}

/// Who a request on the public host would read an artifact's site as, and
/// the browser session (its cookie's SHA-256) a site session made for them
/// ends with: on a hosted daemon, the browser's session (the owner, a
/// person, a guest), the daemon token's owner, or with neither a link
/// viewer; on a local daemon, the owner alone. `None` for anyone else.
pub fn request_holder(
    s: &AppState,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> Option<(Holder, Option<String>)> {
    let token = crate::auth::has_token(headers, &s.token);
    if s.hosted.is_none() {
        let who = crate::identity::Identity::from_parts(headers, extensions, &s.token);
        return who.is_owner().then_some((Holder::Owner, None));
    }
    let h = extensions.get::<crate::hosted::HostedRequest>()?;
    match &h.session {
        Some(who) => {
            let holder = if who.owner {
                Holder::Owner
            } else if who.member() {
                Holder::Person(who.viewer.public_id.clone())
            } else if who.guest {
                Holder::Guest(who.viewer.public_id.clone())
            } else {
                return None;
            };
            Some((holder, h.cookie_sha256.clone()))
        }
        None if token => Some((Holder::Owner, None)),
        None if headers.contains_key(header::AUTHORIZATION) => None,
        None => Some((Holder::Link, None)),
    }
}

/// The holder the site cookie of `headers` names on artifact `aid`, when
/// they may read it now, and the session's [`SiteSessionHash`].
///
/// # Errors
/// The store's.
pub async fn caller_holder(
    s: &AppState,
    headers: &HeaderMap,
    aid: &ArtifactId,
) -> Result<Option<(Holder, SiteSessionHash)>, ApiError> {
    let Some(id) = cookie_value(headers, site_cookie_name(secure(s))) else {
        return Ok(None);
    };
    let hash = clax_core::secret::sha256_hex(&id);
    let (aid, hosted) = (aid.clone(), s.hosted.is_some());
    s.store_call(move |st| {
        Ok(match st.site_session_of_hash(&hash, &aid)? {
            Some(h) if holder_reads(st, hosted, &h, &aid)? => Some((h, SiteSessionHash(hash))),
            _ => None,
        })
    })
    .await
}

/// The access check of a site request (see the module docs): inserts
/// [`SiteCaller`], or answers. A request on no site host passes untouched.
/// A request a clax's own server handed over
/// ([`crate::clax_link::HandedCaller`]) is its decided caller's, read from
/// no cookie, once that caller still reads the artifact by this store's
/// rows (a holder by [`holder_reads`], a visitor while the site is open to
/// the world); else 403 `not_admitted`.
pub async fn site_access_layer(
    State(s): State<AppState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let Some(site) = req.extensions().get::<SiteRequest>().cloned() else {
        return next.run(req).await;
    };
    if let Some(crate::clax_link::HandedCaller(caller)) =
        req.extensions_mut()
            .remove::<crate::clax_link::HandedCaller>()
    {
        let (aid, hosted, who) = (site.artifact.clone(), s.hosted.is_some(), caller.clone());
        let reads = s
            .store_call(move |st| {
                let world = st.site_open_to_world(&aid)?;
                let reads = match &who {
                    SiteCaller::Holder(h) => holder_reads(st, hosted, h, &aid)?,
                    SiteCaller::Visitor(_) => world,
                };
                Ok((reads, world))
            })
            .await;
        let world = match reads {
            Ok((true, world)) => world,
            Ok((false, _)) => {
                let mut res = ApiError::forbidden(
                    "not_admitted",
                    "the caller this request was handed over with does not read this artifact's site",
                )
                .into_response();
                res.extensions_mut().insert(SiteAnswer::default());
                return res;
            }
            Err(e) => return e.into_response(),
        };
        req.extensions_mut().insert(caller);
        let mut res = next.run(req).await;
        res.extensions_mut().insert(SiteAnswer {
            world,
            public: false,
        });
        return res;
    }
    let holder = match caller_holder(&s, req.headers(), &site.artifact).await {
        Ok(h) => h,
        Err(e) => return e.into_response(),
    };
    let aid = site.artifact.clone();
    let world = match s.store_call(move |st| st.site_open_to_world(&aid)).await {
        Ok(w) => w,
        Err(e) => return e.into_response(),
    };
    let caller = match holder {
        Some((h, hash)) => {
            req.extensions_mut().insert(hash);
            SiteCaller::Holder(h)
        }
        None if world => {
            let path = req.uri().path().to_string();
            let secure = secure(&s);
            let keys = s.visitor_keys();
            let held = cookie_value(req.headers(), visitor_cookie_name(secure))
                .filter(|v| visitor_secret_ok(&keys, v));
            // Only a navigation and the runtime's own calls set the cookie: a
            // file or an asset a shared cache may keep never does. Two first
            // requests at once each set one; the browser keeps the last set.
            let mints = held.is_none()
                && (navigation(req.method(), req.headers())
                    || req.uri().path().starts_with("/_clax/api/"));
            let partitioned = framed(req.headers());
            let secret = held.unwrap_or_else(|| mint_visitor_secret(&keys));
            req.extensions_mut().insert(SiteCaller::Visitor(visitor_id(
                &keys,
                &site.artifact,
                &secret,
            )));
            let mut res = next.run(req).await;
            if mints {
                res.headers_mut().append(
                    header::SET_COOKIE,
                    visitor_cookie(secure, partitioned, &secret),
                );
            }
            // The runtime's answers are the caller's own (its documents,
            // its whoami): never a shared cache's.
            res.extensions_mut().insert(SiteAnswer {
                world: true,
                public: !path.starts_with("/_clax/api/"),
            });
            return res;
        }
        None if navigation(req.method(), req.headers()) => {
            let next = req
                .uri()
                .path_and_query()
                .map_or("/", |p| p.as_str())
                .to_string();
            let next = safe_next(&next);
            let after = FramedSigninAfter::Navigation;
            let mut res = match framed_signin(&s, req.headers(), &site.artifact, &next, after).await
            {
                Some(page) => page,
                None => signin(&s, req.headers(), &next),
            };
            res.extensions_mut().insert(SiteAnswer::default());
            return res;
        }
        None => {
            let mut res = ApiError::new(
                StatusCode::UNAUTHORIZED,
                "site_session_required",
                "this artifact's site needs a site session: open it from Clax",
            )
            .into_response();
            res.extensions_mut().insert(SiteAnswer::default());
            return res;
        }
    };
    req.extensions_mut().insert(caller);
    let mut res = next.run(req).await;
    res.extensions_mut().insert(SiteAnswer {
        world,
        public: false,
    });
    res
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_cookie_is_host_only_and_http_only_and_partitioned_in_a_frame() {
        let framed = site_cookie(true, true, "v").to_str().unwrap().to_string();
        assert_eq!(
            framed,
            "__Host-clax_site=v; Path=/; HttpOnly; Secure; SameSite=None; Partitioned"
        );
        let top = site_cookie(true, false, "v").to_str().unwrap().to_string();
        assert_eq!(
            top,
            "__Host-clax_site=v; Path=/; HttpOnly; Secure; SameSite=Lax"
        );
        let local = site_cookie(false, false, "v").to_str().unwrap().to_string();
        assert_eq!(local, "clax_site=v; Path=/; HttpOnly; SameSite=Lax");
        assert!(!local.contains("Domain") && !local.contains("Max-Age"));
    }

    #[test]
    fn the_state_cookie_is_sent_to_the_session_alone_for_ten_minutes() {
        assert_eq!(
            state_cookie(true, true, "s").to_str().unwrap(),
            "__Host-clax_site_state=s; Path=/; Max-Age=600; HttpOnly; Secure; SameSite=None; Partitioned"
        );
        assert_eq!(
            state_cookie(false, false, "s").to_str().unwrap(),
            "clax_site_state=s; Path=/; Max-Age=600; HttpOnly; SameSite=Lax"
        );
        assert!(
            clear_state_cookie(false, true)
                .to_str()
                .unwrap()
                .starts_with("clax_site_state=; Path=/; Max-Age=0;")
        );
        assert_ne!(new_state(), new_state());
        // On https the state is `__Host-`: host-only, `Path=/`, never a
        // `Domain`, so no sibling host's cookie can stand for it.
        for partitioned in [false, true] {
            let c = state_cookie(true, partitioned, "s")
                .to_str()
                .unwrap()
                .to_string();
            assert!(c.starts_with("__Host-clax_site_state=s; Path=/;"), "{c}");
            assert!(c.contains("Secure") && !c.contains("Domain"), "{c}");
        }
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("clax_site_state=planted; __Secure-clax_site_state=planted"),
        );
        assert_eq!(state_in(&h, true), None, "a cookie a sibling could set");
        assert_eq!(state_in(&h, false).as_deref(), Some("planted"));
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("__Host-clax_site_state=mine"),
        );
        assert_eq!(state_in(&h, true).as_deref(), Some("mine"));
    }

    #[test]
    fn a_private_sites_response_is_private_to_its_browser() {
        let with = |cache: Option<&str>| {
            let mut r = Response::new(Body::empty());
            if let Some(c) = cache {
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_str(c).unwrap());
            }
            r.headers_mut().insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            let mut r = r;
            cache_headers(r.headers_mut(), false);
            assert!(
                r.headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .is_none()
            );
            r.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(
            with(Some("public, max-age=31536000, immutable")),
            "private, max-age=31536000, immutable"
        );
        assert_eq!(with(Some("no-cache")), "private, no-cache");
        assert_eq!(with(Some("no-store")), "no-store");
        assert_eq!(with(None), "private");
    }

    #[test]
    fn the_visitor_cookie_lasts_a_year_and_holds_a_secret_not_the_id() {
        let c = visitor_cookie(true, false, "s")
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            c,
            "__Host-clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; Secure; SameSite=Lax"
        );
        let local = visitor_cookie(false, false, "s")
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            local,
            "clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax"
        );
        // Set for a frame (the shell's, or another site's that may frame
        // it), partitioned as the site cookie is.
        assert_eq!(
            visitor_cookie(true, true, "s").to_str().unwrap(),
            "__Host-clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; Secure; SameSite=None; Partitioned"
        );
        assert_eq!(
            visitor_cookie(false, true, "s").to_str().unwrap(),
            "clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; Secure; SameSite=None; Partitioned"
        );
        let tok = VisitorKeys::of_token("tok");
        let secret = mint_visitor_secret(&tok);
        assert!(visitor_secret_ok(&tok, &secret));
        assert!(!visitor_secret_ok(
            &VisitorKeys::of_token("another token"),
            &secret
        ));
        let (nonce, _) = secret.split_once('.').unwrap();
        for forged in [
            nonce.to_string(),
            format!("{nonce}.00000000000000000000000000000000"),
            "v_0123456789abcdef012345".to_string(),
            clax_core::secret::token("").expose().to_string(),
        ] {
            assert!(!visitor_secret_ok(&tok, &forged), "{forged}");
        }
        let a = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let b = ArtifactId::parse("8q3k9mzx2b4t").unwrap();
        let id = visitor_id(&tok, &a, &secret);
        assert!(id.starts_with("v_") && id.len() == 24, "{id}");
        assert_eq!(id, visitor_id(&tok, &a, &secret));
        assert_ne!(id, visitor_id(&tok, &b, &secret));
        assert!(clax_core::db::doc_path(&format!("data/users/{id}/n")).is_ok());
    }

    #[test]
    fn the_keys_made_from_the_token_make_what_the_token_makes() {
        let keys = VisitorKeys::of_token("tok");
        let secret = mint_visitor_secret(&keys);
        let (nonce, mac) = secret.split_once('.').unwrap();
        assert_eq!(
            mac,
            crate::hosted::keyed_mac("tok", VISITOR_SECRET_LABEL, nonce)
        );
        let a = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let mac =
            crate::hosted::keyed_mac("tok", VISITOR_ID_LABEL, &format!("{secret} {}", a.as_str()));
        assert_eq!(visitor_id(&keys, &a, &secret), format!("v_{}", &mac[..22]));
        // They cross as hex, and hold nothing of the token.
        let wire = serde_json::to_string(&keys).unwrap();
        assert!(!wire.contains("tok"), "{wire}");
        assert_eq!(serde_json::from_str::<VisitorKeys>(&wire).unwrap(), keys);
        assert!(serde_json::from_str::<VisitorKeys>(r#"{"secret":"zz","id":"00"}"#).is_err());
        assert!(
            !format!("{keys:?}").contains(&wire[12..20]),
            "Debug shows no key"
        );
    }

    #[test]
    fn a_world_visitors_answer_revalidates_every_time_and_a_cookie_is_private() {
        let after = |cc: &str, cookie: bool, world: bool| {
            let mut r = Response::new(Body::empty());
            let h = r.headers_mut();
            h.insert(header::CACHE_CONTROL, HeaderValue::from_str(cc).unwrap());
            h.insert(
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                HeaderValue::from_static("*"),
            );
            if cookie {
                h.insert(header::SET_COOKIE, HeaderValue::from_static("a=b"));
            }
            cache_headers(r.headers_mut(), world);
            assert!(
                r.headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .is_none()
            );
            r.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .to_string()
        };
        let year = "public, max-age=31536000, immutable";
        assert_eq!(after("no-cache", false, true), "public, no-cache");
        let mut r = Response::new(Body::empty());
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        cache_headers(r.headers_mut(), true);
        assert_eq!(
            r.headers()[header::VARY],
            "Cookie",
            "a public answer varies by Cookie"
        );
        assert_eq!(after(year, false, true), "public, no-cache");
        assert_eq!(after("no-store", false, true), "no-store");
        assert_eq!(after("no-cache", true, true), "private, no-store");
        assert_eq!(after(year, true, false), "private, no-store");
        assert_eq!(
            after("no-cache", false, false),
            "private, no-cache",
            "anyone else's is private"
        );
    }

    #[test]
    fn next_stays_on_the_site_host() {
        for (given, want) in [
            ("/", "/"),
            ("/_clax/v/3/?x=1", "/_clax/v/3/?x=1"),
            ("https://evil.example/", "/"),
            ("//evil.example/", "/"),
            ("/\\evil.example", "/"),
            ("evil", "/"),
            ("", "/"),
            ("/a\nb", "/"),
        ] {
            assert_eq!(safe_next(given), want, "{given:?}");
        }
        let long = format!("/{}", "a".repeat(MAX_NEXT));
        assert_eq!(safe_next(&long), "/");
        assert_eq!(safe_next(&long[..MAX_NEXT]), &long[..MAX_NEXT]);
    }

    #[test]
    fn a_navigation_is_a_top_level_document_get() {
        let mut h = HeaderMap::new();
        h.insert("accept", HeaderValue::from_static("text/html,*/*"));
        assert!(navigation(&Method::GET, &h));
        assert!(!navigation(&Method::POST, &h));
        h.insert("sec-fetch-mode", HeaderValue::from_static("cors"));
        assert!(navigation(&Method::GET, &h), "a client's fetch of a page");
        h.insert("sec-fetch-dest", HeaderValue::from_static("script"));
        assert!(!navigation(&Method::GET, &h));
        h.remove("sec-fetch-dest");
        h.insert("accept", HeaderValue::from_static("application/json"));
        assert!(!navigation(&Method::GET, &h));
        h.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        h.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(navigation(&Method::GET, &h));
        h.insert("sec-fetch-dest", HeaderValue::from_static("iframe"));
        assert!(navigation(&Method::GET, &h) && framed(&h));
        h.insert("sec-fetch-dest", HeaderValue::from_static("image"));
        assert!(!navigation(&Method::GET, &h) && !framed(&h));
        assert!(!navigation(&Method::GET, &HeaderMap::new()));
    }
}
