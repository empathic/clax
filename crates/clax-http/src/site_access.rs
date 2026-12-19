//! Who may read an artifact's site, decided on every request to its site
//! host ([`site_access_layer`]) by the artifact's app object
//! ([`crate::app_access::AppSites`], the access design of 2026-12-17), from
//! the facts it keeps: no request asks the instance.
//!
//! - The site cookie ([`SITE_COOKIE`], on `https` [`SECURE_SITE_COOKIE`])
//!   holds a pass ([`pass_in`]). A pass the app object serves lets its
//!   holder in, mapped to the caller the routes below read
//!   ([`caller_of`]); one only older than the site's generation is renewed
//!   by its shell object first (rule 11) and the browser's cookie set to
//!   the new one; a share removed, a link turned off, a clax closed or a
//!   browser signed out refuses the very next request once the shell
//!   object delivered it. A socket opened on it keeps [`SiteCredentials`]
//!   (the pass, on the socket) and is checked again by them
//!   ([`SiteCredentials::check`]) whenever its app object keeps new facts
//!   (`Event::SiteAccess`) and when its host reopens it.
//! - A site open to the world is read without a pass, as a
//!   [`SiteCaller::Visitor`], known by the visitor cookie
//!   ([`VISITOR_COOKIE`], on `https` [`SECURE_VISITOR_COOKIE`]: host-only,
//!   `HttpOnly`, `Path=/`, `SameSite=Lax`, a year), which the first
//!   navigation or `/_clax/api/` response without one sets: it holds a
//!   secret this daemon minted (anything else is replaced), from which
//!   [`visitor_id`] derives their ID.
//! - Every response the access decides carries no
//!   `Access-Control-Allow-Origin`, one that sets a cookie is `private,
//!   no-store`, a world visitor's revalidates on every request, and anyone
//!   else's is private to their browser; every site response carries
//!   the site's isolation headers ([`site_response_headers`]).
//! - Without a pass served, a navigation (top-level, or of a frame) is sent
//!   to the public host's
//!   `/site-signin?host=<host>&next=<path>&state=<state>`, which gets the
//!   browser a pass when it may read the artifact, except a frame that
//!   sends none of the site's cookies, which gets [`no_cookie_page`] (the
//!   browser keeps them from it); anything else answers 401
//!   `site_session_required`.
//!
//! The cookie is host-only, `HttpOnly` and `Path=/`, and lasts as long as
//! the browser's session; the pass in it as long as its session. Set for
//! the shell's frame (a third-party context on a site domain of its own)
//! it is `SameSite=None; Secure; Partitioned`, keyed to the shell's site;
//! for a top-level visit, `SameSite=Lax`.
//!
//! A pass never travels in an address or a message: the instance has the
//! clax's shell object hold it for a single-use code, a minute long and
//! bound to the site's **state**, and hands out the code
//! (`crate::access_notices::hold_for_code`).
//!
//! A state is a secret the browser holds in a cookie of the site host
//! ([`STATE_COOKIE`], on `https` [`SECURE_STATE_COOKIE`]: host-only,
//! `HttpOnly`, `Path=/`, shared by the browser's handshakes,
//! [`state_for`]), which the site issued and signed for its clax
//! ([`new_state_secret`]: a MAC under a key only the site's server holds,
//! ten minutes long by the server's clock). The secret is in no address,
//! body or message: they carry its SHA-256 ([`state_hash`]), and a code is
//! bound to that. The site spends a code whatever happens, and sets its
//! pass only beside a state cookie it issued whose hash the address
//! names, so a code got for one browser is redeemed in no other, nor off
//! any browser by whoever read the code and the hash. A top-level
//! handshake's state is set by the site's redirect to `/site-signin`,
//! which names its hash (`&state=`) and comes back to
//! `/_clax/session?code=&state=`; a frame's by `/_clax/session/start`,
//! which hands the hash to the shell (`postMessage`); the shell gets a
//! code (`POST /api/artifacts/<id>/pass` with the hash) and sends the
//! frame to `/_clax/session?code=&state=` with both. An address with a
//! code is never answered with a document.

use crate::app_access::Served;
use crate::error::ApiError;
use crate::host::SiteRequest;
use crate::hosted::cookie_value;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use clax_core::ArtifactId;
use clax_core::access::app::Authority;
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

/// The pass a request's [`SiteCaller::Holder`] was served on.
/// [`site_access_layer`] inserts it beside the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SitePass(pub String);

/// What a socket opened on a site host keeps, on the socket itself, to
/// check its caller again (after its app object kept new facts, or when
/// its host reopens it; rule 10): the pass it lives by, or a world
/// visitor's visitor ID.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteCredentials {
    Pass(String),
    Visitor(String),
}

impl SiteCredentials {
    /// The credentials of a site request whose caller is `caller`, from
    /// its `extensions` ([`SitePass`]); `None` for a holder served on no
    /// pass.
    pub fn of(caller: &SiteCaller, extensions: &axum::http::Extensions) -> Option<SiteCredentials> {
        match caller {
            SiteCaller::Holder(_) => extensions
                .get::<SitePass>()
                .map(|p| SiteCredentials::Pass(p.0.clone())),
            SiteCaller::Visitor(v) => Some(SiteCredentials::Visitor(v.clone())),
        }
    }

    /// Whether these are a world visitor's.
    pub fn visitor(&self) -> bool {
        matches!(self, SiteCredentials::Visitor(_))
    }

    /// What a socket living by these is judged by (rule 10).
    pub fn attachment(&self) -> clax_core::access::app::SocketAttachment {
        clax_core::access::app::SocketAttachment {
            pass: match self {
                SiteCredentials::Pass(p) => Some(p.clone()),
                SiteCredentials::Visitor(_) => None,
            },
            needs: clax_core::db::Level::Public,
        }
    }

    /// Who these let in on artifact `aid`'s site now, as its app object
    /// decides a socket (rule 10): a pass it serves, renewed in place when
    /// it is only older than the site's generation (the check waits for
    /// the renewal meanwhile); a visitor while the site is open to the
    /// world. `None` when they no longer let anyone in.
    ///
    /// # Errors
    /// `WouldBlock` while the socket is held (rule 10: its renewal not
    /// answered yet), which closes nothing; the stores'.
    pub async fn check(
        &self,
        s: &AppState,
        aid: &ArtifactId,
    ) -> clax_core::Result<Option<SiteCaller>> {
        Ok(self.verdict(s, aid).await?.ok())
    }

    /// [`SiteCredentials::check`], with why they no longer let anyone in.
    ///
    /// # Errors
    /// As [`SiteCredentials::check`]'s.
    pub async fn verdict(
        &self,
        s: &AppState,
        aid: &ArtifactId,
    ) -> clax_core::Result<std::result::Result<SiteCaller, clax_core::access::app::Refusal>> {
        use clax_core::access::app::SocketState;
        let att = self.attachment();
        let (st, id) = (s.clone(), aid.clone());
        // The hosts' calls are not `Send` on wasm32: on a task of its own.
        let (state, _) =
            clax_rt::spawn(async move { st.apps.socket(&*st.access, &id, &att).await })
                .await
                .map_err(|_| clax_core::CoreError::TaskFailed)??;
        let authority = match state {
            SocketState::Live(a) => a,
            SocketState::Held => {
                return Err(clax_core::CoreError::WouldBlock {
                    what: "a socket's renewal",
                });
            }
            SocketState::Close(why) => return Ok(Err(why)),
        };
        let visitor = match self {
            SiteCredentials::Visitor(v) => v.clone(),
            SiteCredentials::Pass(_) => {
                return caller_of(s, &authority, String::new).await.map(Ok);
            }
        };
        Ok(Ok(SiteCaller::Visitor(visitor)))
    }
}

/// What artifact `aid`'s app object decides of a request with `pass` (a
/// navigation when `page_load`), on a task of its own: the hosts' calls
/// are not `Send` on wasm32.
async fn decide(
    s: &AppState,
    aid: &ArtifactId,
    pass: Option<String>,
    page_load: bool,
) -> clax_core::Result<Served> {
    let (s, aid) = (s.clone(), aid.clone());
    clax_rt::spawn(async move {
        let ask = clax_core::access::app::Request {
            pass: pass.as_deref(),
            needs: clax_core::db::Level::Public,
            page_load,
        };
        s.apps.decide(&*s.access, &aid, &ask).await
    })
    .await
    .map_err(|_| clax_core::CoreError::TaskFailed)?
}

/// The caller a site request served on `authority` reads as, so the routes
/// below the access layer decide as they did: a pass's holder (the owner,
/// a person, a guest at `public`, or the link), or a visitor by the ID
/// `visitor` gives.
///
/// # Errors
/// The store's.
pub async fn caller_of(
    s: &AppState,
    authority: &clax_core::access::app::Authority,
    visitor: impl FnOnce() -> String,
) -> clax_core::Result<SiteCaller> {
    use clax_core::access::Holder as PassHolder;
    use clax_core::access::app::Authority;
    let claims = match authority {
        Authority::Visitor => return Ok(SiteCaller::Visitor(visitor())),
        Authority::Pass(c) => c.clone(),
    };
    let PassHolder::Session(h) = &claims.holder else {
        return Ok(SiteCaller::Holder(Holder::Link));
    };
    let pid = h.person.clone();
    let owner = s
        .store
        .call(move |st| Ok(st.owner_viewer(false)?.public_id == pid))
        .await?;
    Ok(SiteCaller::Holder(if owner {
        Holder::Owner
    } else if claims.level == clax_core::db::Level::Public {
        Holder::Guest(h.person.clone())
    } else {
        Holder::Person(h.person.clone())
    }))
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
/// `SameSite=Lax` (`Secure` when `secure`), for [`VISITOR_MAX_AGE_S`].
pub fn visitor_cookie(secure: bool, value: &str) -> HeaderValue {
    let name = visitor_cookie_name(secure);
    let tail = if secure {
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

/// What the root of every artifact's own keys is keyed by
/// ([`VisitorKeys::of_clax`]): labels of their own, so the instance's
/// keys ([`VisitorKeys::of_token`]), which the Worker holds for the
/// cookies minted before sites had keys of their own
/// ([`crate::clax_visitors`]), make no artifact's.
const CLAX_ROOT_SECRET_LABEL: &str = "clax per-artifact visitor cookie root";
/// See [`CLAX_ROOT_SECRET_LABEL`].
const CLAX_ROOT_ID_LABEL: &str = "clax per-artifact visitor ID root";

/// The keys a site's visitor secrets and visitor IDs are made with: those
/// [`crate::hosted::keyed_mac`] makes from the daemon token for
/// [`VISITOR_SECRET_LABEL`] and [`VISITOR_ID_LABEL`]
/// ([`crate::hosted::mac_key`]), or an artifact's own
/// ([`VisitorKeys::of_clax`]), which a clax's own server holds in place of
/// the token (`AppState::site_keys`); the token cannot be had back from
/// either. They cross as hex; `Debug` shows neither.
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
    /// The key a site's handshake state secrets are signed with
    /// ([`new_state_secret`]) on a server that serves its sites itself
    /// (the local daemon): made from the secret key for this use alone.
    /// A clax's own server on the Worker signs them with a key its object
    /// made and keeps alone (`AppState::site_state_key`).
    pub fn state_key(&self) -> [u8; 32] {
        clax_core::secret::hmac_sha256(&self.secret, b"clax-site-state-key")
    }

    /// The keys the daemon token `token` makes.
    pub fn of_token(token: &str) -> VisitorKeys {
        VisitorKeys {
            secret: crate::hosted::mac_key(token, VISITOR_SECRET_LABEL),
            id: crate::hosted::mac_key(token, VISITOR_ID_LABEL),
        }
    }

    /// Artifact `aid`'s own keys on the instance whose daemon token is
    /// `token`: [`VisitorKeys::for_clax`] of the root the token makes for
    /// [`CLAX_ROOT_SECRET_LABEL`] and [`CLAX_ROOT_ID_LABEL`], never of the
    /// instance's own keys ([`VisitorKeys::of_token`]). A clax's own server
    /// is sent its artifact's alone ([`crate::site_host::SiteCopy`]): a
    /// visitor secret it mints is taken at that site alone, and neither
    /// the root, the instance's keys nor another artifact's can be had
    /// back from them.
    pub fn of_clax(token: &str, aid: &ArtifactId) -> VisitorKeys {
        VisitorKeys {
            secret: crate::hosted::mac_key(token, CLAX_ROOT_SECRET_LABEL),
            id: crate::hosted::mac_key(token, CLAX_ROOT_ID_LABEL),
        }
        .for_clax(aid)
    }

    /// Artifact `aid`'s keys made from these (a root): each the
    /// HMAC-SHA256, under the key of its label, of [`clax_key_message`] for
    /// that label and the artifact's ID.
    fn for_clax(&self, aid: &ArtifactId) -> VisitorKeys {
        VisitorKeys {
            secret: clax_core::secret::hmac_sha256(
                &self.secret,
                &clax_key_message(VISITOR_SECRET_LABEL, aid),
            ),
            id: clax_core::secret::hmac_sha256(&self.id, &clax_key_message(VISITOR_ID_LABEL, aid)),
        }
    }
}

/// What an artifact's own key of `label` is the MAC of
/// ([`VisitorKeys::for_clax`]): [`CLAX_KEY_PREFIX`], the label, a newline
/// and the artifact's ID. Every other message these keys MAC is newline
/// free (a minted secret's nonce, [`mint_visitor_secret`]; a secret and an
/// artifact's ID, [`visitor_id`]) and none begins so: a MAC a cookie or a
/// visitor ID shows is never an artifact's key.
fn clax_key_message(label: &str, aid: &ArtifactId) -> Vec<u8> {
    let mut m = CLAX_KEY_PREFIX.to_vec();
    m.extend_from_slice(label.as_bytes());
    m.push(b'\n');
    m.extend_from_slice(aid.as_str().as_bytes());
    m
}

/// The start of every message an artifact's own key is made of
/// ([`clax_key_message`]).
const CLAX_KEY_PREFIX: &[u8] = b"clax per-artifact visitor key\n";

/// Whether `v` has a minted visitor secret's form
/// ([`mint_visitor_secret`]: 22 base64url characters, a `.`, 32 lowercase
/// hex digits), whatever key made it: one a clax's own keys refuse may be
/// one the instance's keys made before that clax had its own
/// ([`crate::clax_visitors`]).
pub fn visitor_secret_form(v: &str) -> bool {
    let Some((nonce, mac)) = v.split_once('.') else {
        return false;
    };
    nonce.len() == 22
        && nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && mac.len() == 32
        && mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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

/// `Set-Cookie` for site cookie `value`: host-only, `Path=/`, `HttpOnly`,
/// lasting the browser's session; `SameSite=None; Secure; Partitioned`
/// when `partitioned` (the shell's frame), else `SameSite=Lax`, `Secure`
/// when `secure`. `None` for a value no header may carry.
pub fn site_cookie(secure: bool, partitioned: bool, value: &str) -> Option<HeaderValue> {
    let name = site_cookie_name(secure);
    let tail = if partitioned {
        "; Secure; SameSite=None; Partitioned"
    } else if secure {
        "; Secure; SameSite=Lax"
    } else {
        "; SameSite=Lax"
    };
    HeaderValue::from_str(&format!("{name}={value}; Path=/; HttpOnly{tail}")).ok()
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

/// A new random value: 32 random bytes, base64url (a script's nonce).
pub fn new_state() -> String {
    clax_core::secret::token("").expose().to_string()
}

/// A handshake's state as the browser holds it: the secret its state
/// cookie carries, never an address, a body or a message, and when it
/// expires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateSecret {
    pub secret: String,
    pub expires: i64,
}

impl StateSecret {
    /// What an address, a body or a message carries for this state: the
    /// secret's SHA-256, base64url ([`state_hash`]).
    pub fn hash(&self) -> String {
        state_hash(&self.secret)
    }
}

/// What stands for state secret `secret` outside its cookie: its SHA-256,
/// base64url (43 characters). Codes are bound to it, and a redemption
/// matches it against the cookie's secret.
pub fn state_hash(secret: &str) -> String {
    clax_core::secret::base64url(&clax_core::secret::sha256(secret))
}

/// What a state secret's MAC covers: clax `aid`, the nonce and the expiry.
fn state_signed(aid: &ArtifactId, nonce: &str, expires: i64) -> Vec<u8> {
    format!("clax-site-state\n{aid}\n{nonce}\n{expires}").into_bytes()
}

/// A new state secret for clax `aid`'s site, lasting [`STATE_TTL_SECS`]
/// from `now`: `<nonce>.<expires>.<mac>`, the MAC under `key`, which only
/// the site's server holds (`AppState::state_key`).
pub fn new_state_secret(key: &[u8; 32], aid: &ArtifactId, now: i64) -> StateSecret {
    use clax_core::secret::{base64url, hmac_sha256, random_bytes};
    let nonce = base64url(&random_bytes::<16>());
    let expires = now + STATE_TTL_SECS;
    let mac = base64url(&hmac_sha256(key, &state_signed(aid, &nonce, expires)));
    StateSecret {
        secret: format!("{nonce}.{expires}.{mac}"),
        expires,
    }
}

/// `secret`, when `key` signed it for clax `aid` ([`new_state_secret`])
/// and it has not expired at `now`; anything else (a value planted with
/// `document.cookie`, one made for another clax, one past its life) is
/// `None`.
pub fn verify_state_secret(
    key: &[u8; 32],
    aid: &ArtifactId,
    secret: &str,
    now: i64,
) -> Option<StateSecret> {
    use clax_core::secret::{base64url, constant_time_eq, hmac_sha256};
    let mut parts = secret.split('.');
    let (nonce, expires, mac) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || nonce.len() != 22 {
        return None;
    }
    let expires: i64 = expires.parse().ok()?;
    if now >= expires || expires > now + STATE_TTL_SECS {
        return None;
    }
    let want = base64url(&hmac_sha256(key, &state_signed(aid, nonce, expires)));
    constant_time_eq(want.as_bytes(), mac.as_bytes()).then(|| StateSecret {
        secret: secret.to_string(),
        expires,
    })
}

/// The browser's state secret for clax `aid`'s site, from `headers`'
/// state cookie, when the site issued it and it is still good
/// ([`verify_state_secret`]).
pub fn held_state(s: &AppState, aid: &ArtifactId, headers: &HeaderMap) -> Option<StateSecret> {
    let secret = state_in(headers, secure(s))?;
    verify_state_secret(&s.state_key(), aid, &secret, s.apps.now())
}

/// The handshake state for a request with `headers` on clax `aid`'s
/// site: the browser's own, when its state cookie holds one the site
/// issued with more than half its life left, else a new one. A browser's
/// handshakes share their state while more than half its life is left, so
/// two of its tabs signing in then do not overwrite each other's (the one
/// cookie per host and partition holds one). A handshake that starts once
/// less than half is left sets a new state, and another handshake of that
/// browser still on its way to `/_clax/session`, bound to the old one,
/// fails there and signs in again (a known limit of the access design).
/// A state is the browser's alone either way, and each code bound to it
/// redeems once.
pub fn state_for(s: &AppState, aid: &ArtifactId, headers: &HeaderMap) -> StateSecret {
    let now = s.apps.now();
    match held_state(s, aid, headers) {
        Some(held) if held.expires - now > STATE_TTL_SECS / 2 => held,
        _ => new_state_secret(&s.state_key(), aid, now),
    }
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

/// `Set-Cookie` for state secret `state`, good until it expires.
pub fn state_secret_cookie(s: &AppState, partitioned: bool, state: &StateSecret) -> HeaderValue {
    let left = (state.expires - s.apps.now()).clamp(0, STATE_TTL_SECS);
    state_cookie_with(secure(s), partitioned, &state.secret, left)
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
/// their scope ([`clax_store::access::read_level`]: within their reach
/// their rights, beyond it the shares they hold, then the artifact's
/// link), so on a hosted daemon the owner reads another person's artifact
/// only as one shared with them or open by its link; a guest and a link
/// viewer while it is shared by link. No one reads one that is deleted,
/// that has no version, that does not exist, or (but the owner of a local
/// daemon) whose maker is revoked.
///
/// # Errors
/// The store's.
pub fn holder_reads(
    st: &clax_store::Store,
    hosted: bool,
    holder: &Holder,
    aid: &ArtifactId,
) -> clax_core::Result<bool> {
    use clax_store::access::{Asker, read_level};
    let Some(record) = st
        .clax_access(aid.as_str())?
        .filter(|r| !r.deleted && r.has_version)
    else {
        return Ok(false);
    };
    let rights;
    let asker = match holder {
        Holder::Owner => Asker::Owner { hosted },
        Holder::Person(pid) => {
            rights = match st.person_rights(pid) {
                Ok(r) => r,
                Err(clax_core::CoreError::NotFound | clax_core::CoreError::Invalid { .. }) => {
                    return Ok(false);
                }
                Err(e) => return Err(e),
            };
            Asker::Person {
                public_id: pid,
                rights: &rights,
            }
        }
        Holder::Guest(_) => Asker::Guest,
        Holder::Link => Asker::Link,
    };
    Ok(read_level(&record, asker).is_ok())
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

/// `frame-ancestors 'self' <shell origins>` for the site whose `Host` is
/// `host` ([`shell_origins`]): only the artifact's own pages and the shell
/// may frame a site page.
pub fn frame_ancestors(s: &AppState, host: &str) -> String {
    frame_ancestors_of(hosted_origin(s), embed_shell(s), host)
}

/// [`frame_ancestors`] from the hosted public origin and an embedding
/// app's shell origin.
fn frame_ancestors_of(hosted: Option<&str>, embed: Option<&str>, host: &str) -> String {
    let mut p = String::from("frame-ancestors 'self'");
    for o in shell_origins_of(hosted, embed, host) {
        p.push(' ');
        p.push_str(&o);
    }
    p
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
/// lockdown `Content-Security-Policy` after [`frame_ancestors`]
/// ([`crate::content_policy::lockdown`]), beside any policy the response
/// has (policies only narrow): a 404, a redirect, `/_clax/…` or a refusal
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
    if !policy_set
        && let Ok(v) = HeaderValue::from_str(&crate::content_policy::lockdown(&frame_ancestors_of(
            hosted, embed, host,
        )))
    {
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
/// handshake's state ([`state_for`]), its secret set in the state cookie
/// (partitioned for a frame, `headers` being a framed navigation's) and
/// its hash named in the address.
pub fn signin_redirect(
    s: &AppState,
    aid: &ArtifactId,
    headers: &HeaderMap,
    next: &str,
) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let state = state_for(s, aid, headers);
    let to = signin_url(s, host, next, &state.hash());
    let mut res = (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::SET_COOKIE,
        state_secret_cookie(s, framed(headers), &state),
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
/// [`no_cookie_page`].
pub fn signin(s: &AppState, aid: &ArtifactId, headers: &HeaderMap, next: &str) -> Response {
    if cookieless_frame(s, headers) {
        no_cookie_page(s, headers)
    } else {
        signin_redirect(s, aid, headers, next)
    }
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
    // Inside a script element: no `<` may close it.
    let list = serde_json::json!(shells)
        .to_string()
        .replace('<', "\\u003c");
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><script nonce=\"{nonce}\">const S={list};\
addEventListener(\"message\",e=>{{if(e.source!==parent||!S.includes(e.origin)||!e.data||e.data.type!==\"clax:storage-access\")return;\
Promise.resolve(document.requestStorageAccess?.()).then(()=>!!document.requestStorageAccess,()=>!1)\
.then(g=>parent.postMessage({{type:\"clax:storage-access\",granted:g}},e.origin))}});\
for(const o of S)parent.postMessage({{type:\"clax:no-cookie\"}},o);</script>"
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

/// The pass the site cookie of `headers` holds, and whether it was set for
/// the shell's frame (partitioned): the cookie holds `f.` or `t.` and the
/// pass, so a renewal sets it again as it was.
pub fn pass_in(headers: &HeaderMap, secure: bool) -> Option<(String, bool)> {
    let v = cookie_value(headers, site_cookie_name(secure))?;
    match v.split_once('.') {
        Some(("f", p)) if !p.is_empty() => Some((p.to_string(), true)),
        Some(("t", p)) if !p.is_empty() => Some((p.to_string(), false)),
        _ => None,
    }
}

/// `Set-Cookie` for pass `pass` ([`site_cookie`], its value marked for
/// [`pass_in`]); `None` for anything not shaped as a pass ([`pass_shaped`]).
pub fn pass_cookie(secure: bool, partitioned: bool, pass: &str) -> Option<HeaderValue> {
    let mark = if partitioned { "f" } else { "t" };
    pass_shaped(pass)
        .then(|| site_cookie(secure, partitioned, &format!("{mark}.{pass}")))
        .flatten()
}

/// The longest pass a site takes, in bytes: well past any the shell
/// object issues.
pub const MAX_PASS_LEN: usize = 4096;

/// Whether `pass` is shaped as a pass: base64url, not empty and at most
/// [`MAX_PASS_LEN`] bytes. Anything else, a browser's choosing, is set
/// as no cookie.
pub fn pass_shaped(pass: &str) -> bool {
    !pass.is_empty()
        && pass.len() <= MAX_PASS_LEN
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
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
    let secure = secure(&s);
    let held = pass_in(req.headers(), secure);
    let page_load = navigation(req.method(), req.headers());
    let decided = decide(
        &s,
        &site.artifact,
        held.as_ref().map(|(p, _)| p.clone()),
        page_load,
    )
    .await;
    // A clax that is missing or deleted is answered as one whose pass
    // is refused; so is one whose app object got no generation (rule 3),
    // whose navigation is sent to sign in as a private site's is.
    let decided = match decided {
        Err(clax_core::CoreError::NotFound) if page_load => Ok(Served::Redirect),
        Ok(Served::Refuse(clax_core::access::app::Refusal::NoGeneration)) if page_load => {
            Ok(Served::Redirect)
        }
        Err(clax_core::CoreError::NotFound) => {
            Ok(Served::Refuse(clax_core::access::app::Refusal::NotOpen))
        }
        other => other,
    };
    let (authority, renewed) = match decided {
        Ok(Served::Serve { authority, pass }) => (authority, pass),
        Ok(Served::Redirect) => {
            let next = req
                .uri()
                .path_and_query()
                .map_or("/", |p| p.as_str())
                .to_string();
            let mut res = signin(&s, &site.artifact, req.headers(), &safe_next(&next));
            res.extensions_mut().insert(SiteAnswer::default());
            return res;
        }
        Ok(Served::Refuse(_)) => {
            let mut res = ApiError::new(
                StatusCode::UNAUTHORIZED,
                "site_session_required",
                "this artifact's site needs a pass: open it from Clax",
            )
            .into_response();
            res.extensions_mut().insert(SiteAnswer::default());
            return res;
        }
        Err(e) => return ApiError::from(e).into_response(),
    };
    let aid = site.artifact.clone();
    let world = s.apps.open(&aid).unwrap_or(false);
    if authority == Authority::Visitor {
        let path = req.uri().path().to_string();
        let keys = s.visitor_keys();
        let cookie = cookie_value(req.headers(), visitor_cookie_name(secure));
        let held = cookie.clone().filter(|v| visitor_secret_ok(&keys, v));
        // A cookie the instance's own keys minted before this clax had
        // its own: the visitor it stood for, as the Worker told
        // (`crate::clax_visitors`).
        let told = req
            .extensions()
            .get::<crate::clax_visitors::Told>()
            .cloned();
        let earlier = match cookie.filter(|_| held.is_none()) {
            Some(v) => match crate::clax_visitors::earlier(&s, &v, told.as_ref()).await {
                crate::clax_visitors::Earlier::Known(id) => Some((v, id)),
                crate::clax_visitors::Earlier::Unknown => None,
                crate::clax_visitors::Earlier::Busy(e) => {
                    let mut res = e.into_response();
                    res.extensions_mut().insert(SiteAnswer::default());
                    return res;
                }
            },
            None => None,
        };
        // Only a navigation and the runtime's own calls set the cookie: a
        // file or an asset a shared cache may keep never does. Two first
        // requests at once each set one; the browser keeps the last set.
        let mints =
            held.is_none() && earlier.is_none() && (page_load || path.starts_with("/_clax/api/"));
        let (secret, id) = match (held, earlier) {
            (Some(secret), _) => {
                let id = visitor_id(&keys, &site.artifact, &secret);
                (secret, id)
            }
            (None, Some(known)) => known,
            (None, None) => {
                let secret = mint_visitor_secret(&keys);
                let id = visitor_id(&keys, &site.artifact, &secret);
                (secret, id)
            }
        };
        req.extensions_mut().insert(SiteCaller::Visitor(id));
        let mut res = next.run(req).await;
        if mints {
            res.headers_mut()
                .append(header::SET_COOKIE, visitor_cookie(secure, &secret));
        }
        // The runtime's answers are the caller's own (its documents,
        // its whoami): never a shared cache's.
        res.extensions_mut().insert(SiteAnswer {
            world: true,
            public: !path.starts_with("/_clax/api/"),
        });
        return res;
    }
    let caller = match caller_of(&s, &authority, String::new).await {
        Ok(c) => c,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let pass = renewed.clone().or(held.as_ref().map(|(p, _)| p.clone()));
    if let Some(p) = pass {
        req.extensions_mut().insert(SitePass(p));
    }
    req.extensions_mut().insert(caller);
    let mut res = next.run(req).await;
    // Rule 11: the browser keeps the renewed pass, as its cookie was set.
    if let Some(p) = renewed {
        let partitioned = held.is_some_and(|(_, f)| f);
        if let Some(c) = pass_cookie(secure, partitioned, &p) {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
    }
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
    fn only_a_pass_shaped_value_is_set_as_a_cookie() {
        assert!(pass_cookie(true, true, "AQKE48FGN_x-y").is_some());
        for bad in ["", "a\nb", "a b", "a;b", "a.b", "a=b", "\u{7f}"] {
            assert!(pass_cookie(true, false, bad).is_none(), "{bad:?}");
        }
        assert!(pass_cookie(false, false, &"a".repeat(MAX_PASS_LEN + 1)).is_none());
        assert!(site_cookie(false, false, "a\rb").is_none());
    }

    #[test]
    fn the_cookie_is_host_only_and_http_only_and_partitioned_in_a_frame() {
        let framed = site_cookie(true, true, "v")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            framed,
            "__Host-clax_site=v; Path=/; HttpOnly; Secure; SameSite=None; Partitioned"
        );
        let top = site_cookie(true, false, "v")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            top,
            "__Host-clax_site=v; Path=/; HttpOnly; Secure; SameSite=Lax"
        );
        let local = site_cookie(false, false, "v")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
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
    fn a_state_secret_is_taken_only_as_signed_for_its_clax_within_its_life() {
        let (key, other_key) = ([7u8; 32], [8u8; 32]);
        let aid = ArtifactId::parse("abcdefghjkmn").unwrap();
        let other = ArtifactId::parse("abcdefghjkmp").unwrap();
        let st = new_state_secret(&key, &aid, 1000);
        assert_eq!(st.expires, 1000 + STATE_TTL_SECS);
        assert_eq!(
            verify_state_secret(&key, &aid, &st.secret, 1000),
            Some(st.clone())
        );
        assert_eq!(
            verify_state_secret(&key, &aid, &st.secret, 1000 + STATE_TTL_SECS - 1),
            Some(st.clone())
        );
        assert_eq!(
            verify_state_secret(&key, &aid, &st.secret, 1000 + STATE_TTL_SECS),
            None
        );
        assert_eq!(
            verify_state_secret(&other_key, &aid, &st.secret, 1000),
            None
        );
        assert_eq!(verify_state_secret(&key, &other, &st.secret, 1000), None);
        // A longer life written into it breaks its MAC.
        let (nonce, rest) = st.secret.split_once('.').unwrap();
        let mac = rest.split_once('.').unwrap().1;
        let longer = format!("{nonce}.{}.{mac}", st.expires + 1);
        assert_eq!(verify_state_secret(&key, &aid, &longer, 1000), None);
        for planted in ["", "x", "a.b.c", "a.b.c.d", &st.hash()] {
            assert_eq!(
                verify_state_secret(&key, &aid, planted, 1000),
                None,
                "{planted}"
            );
        }
        assert_eq!(st.hash().len(), 43);
        assert_ne!(st.hash(), st.secret);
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
        let c = visitor_cookie(true, "s").to_str().unwrap().to_string();
        assert_eq!(
            c,
            "__Host-clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; Secure; SameSite=Lax"
        );
        let local = visitor_cookie(false, "s").to_str().unwrap().to_string();
        assert_eq!(
            local,
            "clax_visitor=s; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax"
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

    /// Each artifact's own keys are its own: a secret minted under one
    /// clax's keys is taken at no other's nor under the instance's keys,
    /// and the same browser's IDs differ between them; every minted secret
    /// has the form an earlier one is asked after by.
    #[test]
    fn each_clax_s_visitor_keys_are_its_own() {
        let instance = VisitorKeys::of_token("tok");
        let a = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let b = ArtifactId::parse("8q3k9mzx2b4t").unwrap();
        let (ka, kb) = (
            VisitorKeys::of_clax("tok", &a),
            VisitorKeys::of_clax("tok", &b),
        );
        assert!(ka != kb && ka != instance && kb != instance);
        assert!(
            ka == VisitorKeys::of_clax("tok", &a),
            "the same for the same artifact"
        );
        assert!(
            ka != VisitorKeys::of_clax("another token", &a),
            "another instance's are its own"
        );
        // The instance's keys, which the Worker holds, make no artifact's.
        assert!(ka != instance.for_clax(&a));
        let at_a = mint_visitor_secret(&ka);
        assert!(visitor_secret_ok(&ka, &at_a));
        assert!(!visitor_secret_ok(&kb, &at_a), "not at another clax");
        assert!(!visitor_secret_ok(&instance, &at_a), "nor at the instance");
        let earlier = mint_visitor_secret(&instance);
        assert!(!visitor_secret_ok(&ka, &earlier));
        for s in [&at_a, &earlier] {
            assert!(visitor_secret_form(s), "{s}");
        }
        for s in [
            "",
            "x",
            "v_0123456789abcdef012345",
            &format!("{}.ZZ", &at_a[..22]),
        ] {
            assert!(!visitor_secret_form(s), "{s}");
        }
        // The wire carries a clax's keys alone, never the instance's.
        let wire = serde_json::to_string(&ka).unwrap();
        assert!(!wire.contains(&serde_json::to_string(&instance).unwrap()[11..43]));
    }

    /// An artifact's own key is the MAC of a labelled message, which no
    /// message the instance's keys MAC for a cookie or a visitor ID can be:
    /// those are newline free and never start with the label's prefix.
    #[test]
    fn an_artifact_s_keys_are_made_of_a_message_no_cookie_or_id_is() {
        let aid = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let instance = VisitorKeys::of_token("tok");
        for label in [VISITOR_SECRET_LABEL, VISITOR_ID_LABEL] {
            let m = clax_key_message(label, &aid);
            assert!(m.starts_with(CLAX_KEY_PREFIX) && m.contains(&b'\n'));
            assert!(m.ends_with(format!("{label}\n{}", aid.as_str()).as_bytes()));
        }
        assert!(CLAX_KEY_PREFIX.contains(&b'\n'));
        for _ in 0..32 {
            let s = mint_visitor_secret(&instance);
            let (nonce, _) = s.split_once('.').unwrap();
            assert!(!nonce.contains('\n') && !nonce.as_bytes().starts_with(CLAX_KEY_PREFIX));
            let id_msg = format!("{s} {}", aid.as_str());
            assert!(!id_msg.contains('\n'));
        }
        // Not the bare artifact ID's MAC.
        let k = instance.for_clax(&aid);
        assert_ne!(
            k.secret,
            clax_core::secret::hmac_sha256(&instance.secret, aid.as_str().as_bytes())
        );
        assert_ne!(
            k.id,
            clax_core::secret::hmac_sha256(&instance.id, aid.as_str().as_bytes())
        );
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
