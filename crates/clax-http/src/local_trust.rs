//! What a local daemon trusts a request for: nothing for reaching its port.
//!
//! Owner power on a local daemon needs the daemon token (`<home>/daemon.json`,
//! readable by the owner's OS user alone) or an owner browser session that a
//! token holder opened for a browser (`clax open`, `clax login`): `POST
//! /api/browser-login` makes a one-use login code, and `GET /login` redeems
//! it in the browser. A session is two secrets: its cookie, which the
//! browser holds as its owner and events cookies ([`session_cookies`]), and
//! its proof, which the login's page writes into the origin's
//! `localStorage` ([`PROOF_STORAGE_KEY`], [`login_page`]) and the shell
//! sends beside the cookie ([`PROOF_HEADER`], or [`PROOF_PARAM`] on the
//! realtime routes, [`takes_proof_param`]). No owner credential is derived
//! from, or handed out against, anything a process on the machine can
//! forge: `Sec-Fetch-Site`, `Origin`, `Host` or `X-Clax-Channel`.
//!
//! - [`OwnerSessions`] keeps the live sessions in memory, loaded on start
//!   and changed with every open and end, so checking a cookie reads no
//!   store; the store keeps them across restarts
//!   ([`clax_store::browser_login`]). Every session ends at once on
//!   `DELETE /api/browser-login` (`clax logout`,
//!   [`OwnerSessions::end_all`]), and so do the event streams and sockets
//!   opened with one ([`OwnerSessions::ended`]).
//! - Cookies ignore ports, `localStorage` does not: a browser sends the
//!   owner cookie to every server on the daemon's host name it is
//!   navigated to, but only the daemon's own origin reads the proof. A
//!   cookie without its proof is nothing: no credential, and nothing the
//!   daemon keeps of the request.
//! - [`sessions`] notes a request that carries a live session's cookie and
//!   its proof, from this machine, as an [`OwnerSession`].
//!   [`crate::identity::Identity`] reads it into its
//!   [`crate::identity::Browser`].
//! - [`gate`] lets a request with no credential reach only what anyone may:
//!   the paths [`open_to_anyone`] names, and a site host's requests (its
//!   access decides each). Anything else answers 401 `no_credential`; a
//!   browser's page load gets [`COLD_BROWSER_PAGE`]. A `clax_viewer` cookie
//!   is a credential, a viewer's, except beside a live session's cookie
//!   ([`holds_live_session`]): a browser of the owner's is the owner or no
//!   one, never a viewer it was before its login.
//!
//! A hosted daemon serves the internet and signs browsers in its own way
//! ([`crate::hosted`]): none of this applies there.

use crate::error::ApiError;
use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use clax_core::audit::AuditCtx;
use clax_core::grants::{Capabilities, Party};
use clax_core::secret::{Secret, sha256_hex};
use clax_core::working::Clock;
use clax_store::Store;
use clax_store::browser_login::OpenedOwnerSession;
use clax_store::browser_login::{OWNER_SESSION_PREFIX, OWNER_SESSION_TTL_SECS};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// One live session as [`OwnerSessions`] keeps it: its expiry, its
/// proof's SHA-256 (lowercase hex), and what its holder holds under the
/// live grants ([`Store::capabilities_of`]), read when it was loaded or opened
/// and again after every change to the grant graph
/// ([`OwnerSessions::follow`]).
struct Live {
    expires: DateTime<Utc>,
    proof_sha256: String,
    capabilities: Capabilities,
}

impl Live {
    /// Whether the session stands for anything at `now`: within its time,
    /// and its holder holds something. A session's secrets prove which
    /// holder asks and no more; one no grant reaches is no session.
    fn stands(&self, now: DateTime<Utc>) -> bool {
        self.expires > now && !self.capabilities.is_none()
    }
}

/// The live owner browser sessions, by their cookie's SHA-256 (lowercase
/// hex), each with its expiry and its proof's SHA-256. A panic while a lock
/// is held does not poison later requests: every change inserts or removes
/// entries whole.
///
/// Opening and ending hold one lock across both the store's change and the
/// map's, so the two agree however a login and `clax logout` interleave;
/// checking reads the map alone.
pub struct OwnerSessions {
    clock: Arc<dyn Clock>,
    map: RwLock<HashMap<String, Live>>,
    /// What this machine's own programs (the daemon token's) and the Clax
    /// app's own frame hold under the live grants, read with the
    /// sessions'.
    local: RwLock<Local>,
    writes: Mutex<()>,
    /// Counts the ends, so a stream opened with a session hears when one
    /// ended ([`OwnerSessions::ended`]).
    ends: tokio::sync::watch::Sender<u64>,
}

/// What the receivers that are no browser session hold.
struct Local {
    machine: Capabilities,
    frame: Capabilities,
}

impl Local {
    fn read(grants: &[clax_core::grants::Grant]) -> Local {
        Local {
            machine: clax_core::grants::capabilities(&Party::Machine, grants),
            frame: clax_core::grants::capabilities(&Party::AppFrame, grants),
        }
    }
}

impl OwnerSessions {
    /// No sessions, reading the time from `clock`; the machine and the
    /// frame hold nothing until grants are read ([`OwnerSessions::load`]).
    pub fn new(clock: Arc<dyn Clock>) -> OwnerSessions {
        OwnerSessions {
            clock,
            map: RwLock::default(),
            local: RwLock::new(Local {
                machine: Capabilities::none(),
                frame: Capabilities::none(),
            }),
            writes: Mutex::default(),
            ends: tokio::sync::watch::Sender::new(0),
        }
    }

    /// The live sessions `st` holds now, reading the time from its clock.
    ///
    /// # Errors
    /// The store's.
    pub fn load(st: &Store) -> clax_core::Result<OwnerSessions> {
        let s = OwnerSessions::new(st.clock());
        let grants = st.live_grants()?;
        *s.local.write().unwrap_or_else(PoisonError::into_inner) = Local::read(&grants);
        let mut map = s.map.write().unwrap_or_else(PoisonError::into_inner);
        for live in st.live_owner_sessions()? {
            if let Some(at) = parse(&live.expires_at) {
                let capabilities =
                    clax_core::grants::capabilities(&Party::Browser(live.sha256.clone()), &grants);
                map.insert(
                    live.sha256,
                    Live {
                        expires: at,
                        proof_sha256: live.proof_sha256,
                        capabilities,
                    },
                );
            }
        }
        drop(map);
        Ok(s)
    }

    /// Whether the session whose cookie's SHA-256 is `sha256` is live: open,
    /// not ended, and not past its expiry.
    pub fn is_live(&self, sha256: &str) -> bool {
        let now = self.clock.now();
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sha256)
            .is_some_and(|l| l.stands(now))
    }

    /// What the session whose cookie's SHA-256 is `sha256` holds under the
    /// live grants: nothing for one that is not live.
    pub fn capabilities(&self, sha256: &str) -> Capabilities {
        let now = self.clock.now();
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sha256)
            .filter(|l| l.stands(now))
            .map_or_else(Capabilities::none, |l| l.capabilities.clone())
    }

    /// What this machine's own programs hold under the live grants: the
    /// daemon token proves a request is theirs, and this is what it may
    /// do.
    pub fn machine(&self) -> Capabilities {
        self.local
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .machine
            .clone()
    }

    /// What the Clax app's own frame holds under the live grants.
    pub fn frame(&self) -> Capabilities {
        self.local
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .frame
            .clone()
    }

    /// Reads again from `st` what every session holds. The store calls it
    /// after every committed change to the grant graph
    /// ([`OwnerSessions::follow`]), before the write that made the change
    /// returns, so no request that starts after a grant ends sees the
    /// session it ended. A session that holds nothing from then on is live
    /// no longer, and the streams opened with it end
    /// ([`OwnerSessions::ended`]).
    ///
    /// # Errors
    /// The store's.
    pub fn reevaluate(&self, st: &Store) -> clax_core::Result<()> {
        let grants = st.live_grants()?;
        *self.local.write().unwrap_or_else(PoisonError::into_inner) = Local::read(&grants);
        for (sha256, l) in self.map_mut().iter_mut() {
            l.capabilities =
                clax_core::grants::capabilities(&Party::Browser(sha256.clone()), &grants);
        }
        self.ends.send_modify(|n| *n += 1);
        Ok(())
    }

    /// Has `st` tell these sessions of every change to the grant graph
    /// ([`Store::set_grants_listener`], [`OwnerSessions::reevaluate`]). A
    /// read that fails leaves every session holding nothing: a session is
    /// never kept on what it held before a change no one could read.
    pub fn follow(self: &Arc<Self>, st: &Store) {
        let me = Arc::downgrade(self);
        st.set_grants_listener(move |st| {
            let Some(me) = me.upgrade() else {
                return;
            };
            if let Err(e) = me.reevaluate(st) {
                tracing::error!(error = ?e, "the grants could not be read: no session holds anything");
                *me.local.write().unwrap_or_else(PoisonError::into_inner) = Local {
                    machine: Capabilities::none(),
                    frame: Capabilities::none(),
                };
                for l in me.map_mut().values_mut() {
                    l.capabilities = Capabilities::none();
                }
                me.ends.send_modify(|n| *n += 1);
            }
        });
    }

    /// Whether the session whose cookie's SHA-256 is `sha256` is live and
    /// `proof` is its proof. The proof is hashed only when the session is
    /// live.
    pub fn proves(&self, sha256: &str, proof: &str) -> bool {
        self.proven_by(sha256, || sha256_hex(proof))
    }

    /// The time on the clock the sessions' expiries are read against.
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Whether `proof` is the proof of some live session.
    pub fn holds_proof(&self, proof: &str) -> bool {
        let now = self.clock.now();
        let presented = sha256_hex(proof);
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|l| {
                l.stands(now)
                    && clax_core::secret::constant_time_eq(
                        l.proof_sha256.as_bytes(),
                        presented.as_bytes(),
                    )
            })
    }

    /// Whether the session whose cookie's SHA-256 is `sha256` is live.
    fn live(&self, sha256: &str) -> bool {
        let now = self.clock.now();
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sha256)
            .is_some_and(|l| l.stands(now))
    }

    /// Whether the session whose cookie's SHA-256 is `sha256` is live and
    /// its proof's SHA-256 is the one `proof_sha256` gives, which is asked
    /// only for a live session.
    fn proven_by(&self, sha256: &str, proof_sha256: impl FnOnce() -> String) -> bool {
        let now = self.clock.now();
        let map = self.map.read().unwrap_or_else(PoisonError::into_inner);
        let Some(l) = map.get(sha256).filter(|l| l.stands(now)) else {
            return false;
        };
        clax_core::secret::constant_time_eq(l.proof_sha256.as_bytes(), proof_sha256().as_bytes())
    }

    fn writing(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn map_mut(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<String, Live>> {
        self.map.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a session in `st` and counts it live: its cookie and its proof.
    /// The sessions past their expiry leave the map here, as they leave the
    /// store ([`Store::open_owner_session`]), so neither grows with logins.
    ///
    /// # Errors
    /// The store's.
    pub fn open(&self, st: &Store) -> clax_core::Result<OpenedOwnerSession> {
        let _w = self.writing();
        // The owner's, through the browser that redeems the login.
        let opened = st.open_owner_session(clax_core::audit::Via::Shell)?;
        let capabilities = st.capabilities_of(&Party::Browser(opened.live.sha256.clone()))?;
        let now = self.clock.now();
        let mut map = self.map_mut();
        map.retain(|_, l| l.expires > now);
        if let Some(at) = parse(&opened.live.expires_at) {
            map.insert(
                opened.live.sha256.clone(),
                Live {
                    expires: at,
                    proof_sha256: opened.live.proof_sha256.clone(),
                    capabilities,
                },
            );
        }
        drop(map);
        Ok(opened)
    }

    /// How many sessions the map holds, expired ones not yet dropped among
    /// them.
    pub fn len(&self) -> usize {
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether the map holds no session.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether any session is live: not ended and not past its expiry.
    pub fn any_live(&self) -> bool {
        let now = self.clock.now();
        self.map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|l| l.stands(now))
    }

    /// Ends, in `st` and here, every live session whose proof is among
    /// `proofs`, except `keep` (a cookie's SHA-256): how many ended. Only
    /// a request proven with `keep`'s cookie calls it, presenting the
    /// proofs its origin's storage holds ([`login_page`]): those of the
    /// sessions that browser's earlier logins opened, whose cookies it no
    /// longer holds. A session whose proof the caller does not present (any
    /// other browser's) is left alone. The streams opened with an ended
    /// session end ([`OwnerSessions::ended`]).
    ///
    /// # Errors
    /// The store's.
    pub fn retire(
        &self,
        st: &Store,
        ctx: &AuditCtx,
        keep: &str,
        proofs: &[&str],
    ) -> clax_core::Result<usize> {
        let _w = self.writing();
        let presented: Vec<String> = proofs.iter().map(|p| sha256_hex(p)).collect();
        let gone: Vec<String> = self
            .map
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(k, l)| {
                k.as_str() != keep
                    && presented.iter().any(|p| {
                        clax_core::secret::constant_time_eq(l.proof_sha256.as_bytes(), p.as_bytes())
                    })
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut ended = 0;
        for k in &gone {
            if st.end_owner_session(ctx, k)? {
                ended += 1;
            }
            self.map_mut().remove(k);
        }
        if !gone.is_empty() {
            self.ends.send_modify(|n| *n += 1);
        }
        Ok(ended)
    }

    /// Ends the session whose cookie's SHA-256 is `sha256`, in `st` and
    /// here: true when a live one ended. The streams opened with it end
    /// ([`OwnerSessions::ended`]).
    ///
    /// # Errors
    /// The store's.
    pub fn end(&self, st: &Store, ctx: &AuditCtx, sha256: &str) -> clax_core::Result<bool> {
        let _w = self.writing();
        let ended = st.end_owner_session(ctx, sha256)?;
        self.map_mut().remove(sha256);
        self.ends.send_modify(|n| *n += 1);
        Ok(ended)
    }

    /// Ends every owner browser session, in `st` and here: how many live
    /// ones ended. Every browser of the owner's needs a new login code
    /// (`clax open`, `clax login`) after, and every stream opened with a
    /// session ends ([`OwnerSessions::ended`]).
    ///
    /// # Errors
    /// The store's.
    pub fn end_all(&self, st: &Store, ctx: &AuditCtx) -> clax_core::Result<usize> {
        let _w = self.writing();
        let ended = st.end_all_owner_sessions(ctx)?;
        self.map_mut().clear();
        self.ends.send_modify(|n| *n += 1);
        Ok(ended)
    }

    /// Resolves once the session whose cookie's SHA-256 is `sha256` has
    /// ended (at once when it is not live now): what an event stream or
    /// socket opened with that session ends on. A session that lapses at
    /// its expiry while a stream is open is not heard here.
    pub fn ended(
        self: &Arc<Self>,
        sha256: String,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let me = self.clone();
        let mut ends = self.ends.subscribe();
        async move {
            loop {
                if !me.is_live(&sha256) {
                    return;
                }
                if ends.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// What a stream or socket opened by the request whose `extensions` are
/// given ends on besides its own ends: the end of the owner browser session
/// it was opened with ([`OwnerSessions::ended`]), or never for one opened
/// without.
pub fn session_ended(
    sessions: &Arc<OwnerSessions>,
    extensions: &axum::http::Extensions,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    match extensions
        .get::<OwnerSession>()
        .and_then(|m| m.session.clone())
    {
        Some(hash) => Box::pin(sessions.ended(hash)),
        None => Box::pin(std::future::pending()),
    }
}

fn parse(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Marks a request that carries an owner browser credential: a live
/// session's cookie (`session` is its SHA-256) with that session's proof
/// ([`PROOF_HEADER`], [`PROOF_PARAM`]), the cookie as the owner cookie
/// (`owner`) or the events cookie (`events`, which stands for the token on
/// the event streams alone) or both; or the in-process app's own frame
/// ([`OwnerSession::browser`]). Only
/// [`sessions`] and the in-process app's request builder insert it.
#[derive(Clone, Debug)]
pub struct OwnerSession {
    pub session: Option<String>,
    pub owner: bool,
    pub events: bool,
    /// What the session's holder holds under the live grants
    /// ([`OwnerSessions::capabilities`]): never nothing, since a session that
    /// holds nothing is not live.
    pub capabilities: Capabilities,
}

impl OwnerSession {
    /// The mark of the in-process app's own frame: a browser of the
    /// owner's that holds no session of its own, and that no request from
    /// the network can carry.
    pub fn browser() -> OwnerSession {
        OwnerSession {
            session: None,
            owner: true,
            events: false,
            // What the app says of its own frame; what the frame may do is
            // read from its grants as the request arrives ([`sessions`]).
            capabilities: Capabilities::none(),
        }
    }
}

/// The values of every cookie named `name` in `headers`.
fn cookie_values<'a>(headers: &'a HeaderMap, name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .filter(move |(k, _)| *k == name)
        .map(|(_, v)| v)
}

/// The header the shell sends an owner browser session's proof in.
pub const PROOF_HEADER: &str = "x-clax-owner-proof";

/// The query parameter that carries an owner browser session's proof on
/// the routes [`takes_proof_param`] names, whose clients (a WebSocket, an
/// `EventSource`) send no header of their own.
pub const PROOF_PARAM: &str = "owner_proof";

/// The `localStorage` key the proofs are kept under, on the daemon's
/// origin: the login's page ([`login_page`]) keeps each under a key of its
/// own, this one followed by `.` and a label of that proof
/// ([`proof_storage_key`]), so two logins at once never overwrite each
/// other's. `web/shell/src/owner-proof.ts` reads this key and every key
/// it begins, and presents what they hold ([`presented`]).
pub const PROOF_STORAGE_KEY: &str = "clax.owner_proof";

/// The `localStorage` key the login's page keeps `proof`, made at `at`,
/// under: [`PROOF_STORAGE_KEY`], `.`, the time in milliseconds since the
/// epoch as 15 digits, `.`, and the first 16 hex digits of the proof's
/// SHA-256. The time orders the keys, newest last as text sorts them, so a
/// browser presents its newest proofs first; the digest tells two proofs
/// of the same millisecond apart and gives nothing of them away.
pub fn proof_storage_key(proof: &str, at: DateTime<Utc>) -> String {
    format!(
        "{PROOF_STORAGE_KEY}.{:015}.{}",
        at.timestamp_millis().max(0),
        &sha256_hex(proof)[..16]
    )
}

/// The path the login's page retires the browser's superseded sessions at
/// (`POST`, proven with the new session: [`OwnerSessions::retire`]).
pub const RETIRE_PATH: &str = "/api/browser-login/retire";

/// Whether a `GET` of `path` may carry the proof as [`PROOF_PARAM`]: the
/// event streams (`/api/events`, `/api/stream`) and an artifact's room and
/// live sockets (`/api/artifacts/<id>/room`, `/api/artifacts/<id>/live`).
pub fn takes_proof_param(method: &Method, path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    *method == Method::GET
        && matches!(
            segs.as_slice(),
            ["", "api", "events" | "stream"] | ["", "api", "artifacts", _, "room" | "live"]
        )
}

/// The proof a request carries: [`PROOF_HEADER`], else, where
/// [`takes_proof_param`] allows it, [`PROOF_PARAM`] in `uri`'s query.
fn proof_of(method: &Method, uri: &axum::http::Uri, headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get(PROOF_HEADER).and_then(|v| v.to_str().ok()) {
        return Some(v.to_string());
    }
    if !takes_proof_param(method, uri.path()) {
        return None;
    }
    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .find(|(k, _)| k == PROOF_PARAM)
        .map(|(_, v)| v.into_owned())
}

/// How many proofs one request may present ([`presented`]).
pub const MAX_PROOFS: usize = 16;

/// The proofs a [`PROOF_HEADER`] or [`PROOF_PARAM`] value presents: its
/// comma-separated entries, trimmed, at most [`MAX_PROOFS`], each at its
/// place in the value (an empty one proves nothing). A browser presents
/// every proof its origin's storage holds, since its script cannot read
/// which session its `HttpOnly` cookie names: two logins at once can leave
/// it with one login's cookie and both logins' proofs ([`login_page`]).
pub fn presented(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(',').map(str::trim).take(MAX_PROOFS)
}

/// How many values of each of the owner and events cookies one request's
/// session is looked for in ([`live_session`]): a browser holds one of
/// each (two, for a moment, while a login's cookie replaces another).
pub const MAX_SESSION_COOKIES: usize = 8;

/// Whether `v` has the form of a secret [`clax_core::secret::token`] mints
/// with `prefix`: the prefix and 43 base64url characters. Nothing else is
/// hashed or looked up ([`live_session`]).
fn token_shaped(v: &str, prefix: &str) -> bool {
    v.strip_prefix(prefix).is_some_and(|t| {
        t.len() == 43
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

/// The SHA-256 of each session secret `headers`' owner cookie holds, and of
/// each its events cookie holds (both named for the `Host`'s port): only
/// values of a session secret's form ([`token_shaped`]), at most
/// [`MAX_SESSION_COOKIES`] of each cookie.
fn session_hashes(headers: &HeaderMap, hash: &mut dyn FnMut(&str) -> String) -> [Vec<String>; 2] {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    [
        crate::identity::owner_cookie_name(host),
        crate::auth::events_cookie_name(host),
    ]
    .map(|name| {
        cookie_values(headers, &name)
            .filter(|v| token_shaped(v, OWNER_SESSION_PREFIX))
            .take(MAX_SESSION_COOKIES)
            .map(&mut *hash)
            .collect()
    })
}

/// Whether `headers`' owner or events cookies hold a live session's secret,
/// with its proof or without: the request comes from a browser of the
/// owner's, or from whoever took its cookie. It is no credential
/// ([`live_session`] is, with the proof); [`gate`] reads it to give such a
/// request nothing in a viewer's name. The work is bounded as
/// [`live_session`]'s is.
pub fn holds_live_session(headers: &HeaderMap, sessions: &OwnerSessions) -> bool {
    session_hashes(headers, &mut sha256_hex)
        .iter()
        .flatten()
        .any(|h| sessions.live(h))
}

/// The live session whose secret `headers`' owner or events cookies (named
/// for the `Host`'s port) hold: `Ok` with its mark, naming which of the two
/// held it, when one of the proofs `proof` presents ([`presented`]) is its
/// proof; `Err` with the unproven mark when none of them is proven.
///
/// The proofs are tried in the order presented, so a request holding
/// several live cookies (a server on another port can plant one on a
/// longer path, which the browser sends first) is the session of the
/// earliest proof that proves one of them: the login's page presents its
/// own first ([`login_page`]). The work is bounded whatever the request
/// holds: at most [`MAX_SESSION_COOKIES`] values of each cookie and
/// [`MAX_PROOFS`] proofs, each only when it has its secret's form
/// ([`token_shaped`]), each hashed once, and a proof compared only with a
/// live session's.
pub fn live_session(
    headers: &HeaderMap,
    proof: Option<&str>,
    sessions: &OwnerSessions,
) -> Option<OwnerSession> {
    live_session_hashing(headers, proof, sessions, &mut sha256_hex)
}

/// [`live_session`], hashing with `hash` (tests count its calls).
fn live_session_hashing(
    headers: &HeaderMap,
    proof: Option<&str>,
    sessions: &OwnerSessions,
    hash: &mut dyn FnMut(&str) -> String,
) -> Option<OwnerSession> {
    use clax_store::browser_login::OWNER_PROOF_PREFIX;
    let [owner, events] = session_hashes(headers, hash);
    // Each proof's hash, made once and only for a cookie that names a live
    // session, then kept for the other cookies.
    let raw: Vec<&str> = proof.map_or_else(Vec::new, |r| presented(r).collect());
    let mut proof_hashes: Vec<Option<String>> = vec![None; raw.len()];
    let mut proven = |hs: &[String]| -> Option<String> {
        for (i, p) in raw.iter().enumerate() {
            if !token_shaped(p, OWNER_PROOF_PREFIX) {
                continue;
            }
            for h in hs {
                let slot = &mut proof_hashes[i];
                if sessions.proven_by(h, || slot.get_or_insert_with(|| hash(p)).clone()) {
                    return Some(h.clone());
                }
            }
        }
        None
    };
    let (owner_proven, events_proven) = (proven(&owner), proven(&events));
    if owner_proven.is_some() || events_proven.is_some() {
        let owner = owner_proven.is_some();
        let events = events_proven.is_some();
        let session = owner_proven.or(events_proven);
        // The proof says which holder asks; what it may do is its grants'.
        let capabilities = session
            .as_deref()
            .map_or_else(Capabilities::none, |h| sessions.capabilities(h));
        return Some(OwnerSession {
            owner,
            events,
            session,
            capabilities,
        });
    }
    None
}

/// Middleware of a local daemon: notes a request that carries a live owner
/// browser session's cookie and its proof ([`live_session`]) and counts
/// ([`session_counts`]) as that session's ([`OwnerSession`]). Nothing else
/// of a session is kept: a cookie without its proof, or a session on a
/// request that does not count, leaves the request as one with no
/// session. The in-process app's own frame comes noted by the app
/// ([`OwnerSession::browser`]) and is kept on the same terms, with what
/// the frame holds under the live grants. A hosted daemon's requests pass
/// as they are.
pub async fn sessions(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    if s.hosted.is_none() {
        let counts = session_counts(req.headers(), req.extensions());
        // The app's own frame, noted before the router.
        let frame = req.extensions_mut().remove::<OwnerSession>();
        let found = match frame {
            Some(f) => Some(OwnerSession {
                capabilities: s.owner_sessions.frame(),
                ..f
            }),
            None => {
                let proof = proof_of(req.method(), req.uri(), req.headers());
                live_session(req.headers(), proof.as_deref(), &s.owner_sessions)
            }
        };
        if let Some(m) = found.filter(|m| counts && !m.capabilities.is_none()) {
            req.extensions_mut().insert(m);
        }
    }
    next.run(req).await
}

/// Whether a request may be an owner browser session's at all: it names
/// no agent credential of another machine, comes from this machine
/// ([`crate::identity::from_this_machine`]), and names no `Origin` but the
/// daemon's own ([`from_own_origin`]). The session itself is the cookie
/// and its proof ([`live_session`]); this is the rest of the rule, the
/// same for every address and every kind of request.
///
/// The proof is what says a request is the daemon's own page's: another
/// site's page can have a browser send the cookie and cannot read the
/// proof, nor send its header without the daemon's leave. The `Origin`
/// check is for the requests that take the proof in their address and ask
/// no leave, a WebSocket's and an event stream's: a browser names the
/// page's origin on both, so a proof that leaked opens neither from
/// another origin. The page that started a request (`Sec-Fetch-Site`) is
/// no part of the rule.
///
/// [`sessions`] applies the rule as it notes the session, and [`gate`] and
/// [`crate::identity::Identity::from_parts`] each apply it again.
pub fn session_counts(headers: &HeaderMap, extensions: &axum::http::Extensions) -> bool {
    !crate::auth::is_grant_request(headers)
        && crate::identity::from_this_machine(headers, crate::auth::conn_of(extensions))
        && from_own_origin(headers)
}

/// Whether a request names no `Origin`, or the daemon's own
/// (`http://<Host>`).
fn from_own_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    match (origin.to_str().ok(), host) {
        (Some(o), Some(h)) => o.strip_prefix("http://") == Some(h),
        _ => false,
    }
}

/// The owner cookie's paths: every path of the daemon's host, since a
/// browser that holds no credential gets none of its pages ([`gate`]): the
/// shell's pages, the API, and the login route ([`LOGIN_PATH`]), where a
/// browser that already holds a session gets a new one when it logs in again.
pub const OWNER_COOKIE_PATHS: [&str; 1] = ["/"];

/// The events cookie's paths: the event streams (`/api/stream` covers its
/// subscription route).
pub const EVENTS_COOKIE_PATHS: [&str; 2] = ["/api/events", "/api/stream"];

/// `Set-Cookie` values that give a browser on `host` the owner browser
/// session `session`: the owner cookie ([`crate::identity::owner_cookie_name`])
/// on [`OWNER_COOKIE_PATHS`], `SameSite=Lax`, and the events cookie
/// ([`crate::auth::events_cookie_name`]) on [`EVENTS_COOKIE_PATHS`],
/// `SameSite=Strict`; each host-only, `HttpOnly`, for as long as the
/// session lasts ([`OWNER_SESSION_TTL_SECS`]).
pub fn session_cookies(host: &str, session: &Secret) -> Vec<HeaderValue> {
    let owner = crate::identity::owner_cookie_name(host);
    let events = crate::auth::events_cookie_name(host);
    let v = session.expose();
    let age = OWNER_SESSION_TTL_SECS;
    OWNER_COOKIE_PATHS
        .iter()
        .map(|p| format!("{owner}={v}; Path={p}; Max-Age={age}; HttpOnly; SameSite=Lax"))
        .chain(
            EVENTS_COOKIE_PATHS.iter().map(|p| {
                format!("{events}={v}; Path={p}; Max-Age={age}; HttpOnly; SameSite=Strict")
            }),
        )
        .filter_map(|c| HeaderValue::from_str(&c).ok())
        .collect()
}

/// The path a browser redeems a login code at: `GET /login?code=&next=`.
pub const LOGIN_PATH: &str = "/login";

/// The page a redeemed login answers with (200, beside the session's
/// cookies). Its script:
///
/// 1. writes `proof` into the origin's `localStorage` under its own key,
///    `key` ([`proof_storage_key`]), never over another login's;
/// 2. when the storage holds other proofs too ([`PROOF_STORAGE_KEY`] and
///    the keys it begins), presents its own first and then the newest of
///    the others, [`MAX_PROOFS`] in all, to [`RETIRE_PATH`]: the server
///    keeps the session of the earliest proof that proves one of the
///    browser's cookies (its own, unless another login's cookie replaced
///    this one's meanwhile), ends the sessions of the others
///    ([`OwnerSessions::retire`]), and names the places of the proofs that
///    prove no live session now (`dropped`), whose keys the script removes.
///    A proof it did not present is left alone;
/// 3. replaces itself with `next` (a path of this daemon, [`local_path`]).
///
/// A link to `next` stands in where scripts do not run. `nonce` is the
/// script's, which [`login_page_csp`] names.
pub fn login_page(proof: &str, key: &str, next: &str, nonce: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&#39;")
    };
    let js = |s: &str| serde_json::to_string(s).expect("a string serialises");
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Opening Clax</title>\
         <meta name=\"clax-login\" data-proof=\"{proof}\" data-key=\"{own}\" data-next=\"{next}\">\
         <style>:root{{color-scheme:light dark}}\
         body{{font:16px/1.5 system-ui,sans-serif;margin:0;padding:2rem 16px;background:Canvas;color:CanvasText}}</style>\
         <script nonce=\"{nonce}\">(function(){{var d=document.querySelector('meta[name=\"clax-login\"]').dataset,\
         P={kept},o=[],ks,ps,s;\
         function go(){{location.replace(d.next)}}\
         try{{s=localStorage;s.setItem(d.key,d.proof);o=P(s,d.key,{others})}}catch(e){{}}\
         ks=[d.key].concat(o.map(function(x){{return x[0]}}));\
         ps=[d.proof].concat(o.map(function(x){{return x[1]}}));\
         if(ps.length<2||typeof fetch!=='function'){{go();return}}\
         fetch({retire},{{method:'POST',credentials:'same-origin',cache:'no-store',headers:{{{header}:ps.join(',')}}}})\
         .then(function(r){{return r.ok?r.json():null}})\
         .then(function(a){{(a&&a.dropped||[]).forEach(function(j){{if(ks[j])s.removeItem(ks[j])}})}})\
         .catch(function(){{}}).then(go)}})()</script>\
         </head><body><p>Opening Clax… <a href=\"{next}\">Continue</a></p></body></html>",
        proof = esc(proof),
        own = esc(key),
        next = esc(next),
        nonce = esc(nonce),
        kept = proofs_kept_js(),
        others = MAX_PROOFS - 1,
        retire = js(RETIRE_PATH),
        header = js(PROOF_HEADER),
    )
}

/// The one JavaScript statement of which proofs a page presents, which
/// every page this daemon serves with an inline script of its own uses
/// ([`login_page`]; the bare Get in Clax page,
/// `clax-server`'s `shell::get_page`): a `function(s, skip, n)` answering
/// the `[key, proof]` pairs `localStorage` `s` keeps under
/// [`PROOF_STORAGE_KEY`] and the keys it begins, but `skip`, newest first
/// (as text sorts [`proof_storage_key`]'s keys, last), with no value
/// holding a `,`, at most `n`. `web/shell/src/owner-proof.ts` (`ownerProof`)
/// keeps the same rule; `web/e2e/owner-login.spec.ts` checks the three send
/// the same proofs.
pub fn proofs_kept_js() -> String {
    format!(
        "function(s,skip,n){{var K={key},o=[],r=[],i,k,v;\
         for(i=0;i<s.length;i++){{k=s.key(i);if(k&&k!==skip&&(k===K||k.indexOf(K+'.')===0))o.push(k)}}\
         o.sort().reverse();\
         for(i=0;i<o.length&&r.length<n;i++){{v=s.getItem(o[i]);if(v&&v.indexOf(',')<0)r.push([o[i],v])}}\
         return r}}",
        key = serde_json::to_string(PROOF_STORAGE_KEY).expect("a string serialises"),
    )
}

/// The `Content-Security-Policy` of [`login_page`] with script nonce
/// `nonce`: its one script, which may reach this origin alone (to
/// [`RETIRE_PATH`]), inline styles, nothing framing it.
pub fn login_page_csp(nonce: &str) -> String {
    format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'"
    )
}

/// Whether `next`, where a login sends its browser, is a path of this
/// daemon: it starts with one `/`, holds no `\` and no control character,
/// and is at most 2048 bytes. Anything else could send the browser to
/// another origin.
pub fn local_path(next: &str) -> bool {
    next.len() <= 2048
        && next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(char::is_control)
}

/// The paths a local daemon serves a request with no credential on its
/// own host: [`crate::auth::open_without_credential`]'s, the login route
/// ([`LOGIN_PATH`]), and the invite and connect flows, which carry codes
/// and signatures of their own: `/connect/…`, `/join/…`, and
/// `/api/grants…`.
pub fn open_to_anyone(path: &str) -> bool {
    crate::auth::open_without_credential(path)
        || path == LOGIN_PATH
        || path.starts_with("/connect/")
        || path.starts_with("/join/")
        || path == "/api/grants"
        || path.starts_with("/api/grants/")
}

/// Whether a request's `Authorization` names a credential the layers
/// after [`gate`] check: the daemon token, an agent credential of another
/// machine (`Clax-Grant`, `Bearer cxa_…`), or the extension's
/// (`Clax-Extension`, which [`crate::extension::gateway`] checks).
fn authorized(headers: &HeaderMap, token: &str, machine: bool) -> bool {
    (machine && crate::auth::has_token(headers, token))
        || crate::auth::is_grant_request(headers)
        || crate::auth::has_scheme(headers, crate::extension::SCHEME)
}

/// Whether `req` is one of the routes that take the token as `?token=`
/// (percent-decoded), since an `EventSource` or a WebSocket sends no
/// headers: `GET /api/events` and an artifact's room socket
/// (`/api/artifacts/<aid>/room`, [`crate::db_caller::Subscriber`]), and
/// carries it.
fn query_token(req: &Request, token: &str) -> bool {
    let segs: Vec<&str> = req.uri().path().split('/').collect();
    let takes = matches!(
        segs.as_slice(),
        ["", "api", "events"] | ["", "api", "artifacts", _, "room"]
    );
    takes
        && url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
            .any(|(k, v)| k == "token" && crate::auth::token_matches(&v, token))
}

/// The page a browser gets for a page load with no credential on a local
/// daemon: how to open Clax, through the agent or the terminal.
pub const COLD_BROWSER_PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Open Clax</title>
<style>
:root { color-scheme: light dark; --bg: #faf9f7; --fg: #1f1e1c; --muted: #6b6862; --code: #efece6; }
@media (prefers-color-scheme: dark) { :root { --bg: #1b1a18; --fg: #ecebe8; --muted: #a29f98; --code: #2a2926; } }
body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: var(--bg); color: var(--fg);
  font: 16px/1.5 system-ui, -apple-system, sans-serif; padding: 0 16px; }
main { max-width: 32rem; }
h1 { font-size: 1.25rem; margin: 0 0 .5rem; }
p { margin: .5rem 0; color: var(--muted); }
code { background: var(--code); color: var(--fg); padding: .1rem .35rem; border-radius: .25rem; }
</style>
</head>
<body>
<main>
<h1>Open Clax through your agent or terminal</h1>
<p>Ask your agent to open Clax, or run <code>clax open</code> (<code>clax login</code> for a link).</p>
<p>This browser is not signed in to this machine's Clax yet. Opening Clax that way signs it in once.</p>
</main>
</body>
</html>
"#;

/// Whether a request is a browser's page load: a `GET` or `HEAD` that
/// accepts `text/html`, of a path outside the API (`/api…`) and `/mcp…`.
/// It decides no access: only whether a refusal is a page or JSON
/// ([`refuse`]).
pub fn page_load(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && path != "/api"
        && !path.starts_with("/api/")
        && path != "/mcp"
        && !path.starts_with("/mcp/")
        && headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|a| a.contains("text/html"))
}

/// On the response [`refuse`] answers: the request carried no
/// credential.
#[derive(Clone, Copy, Debug)]
pub struct NoCredential;

/// The refusal [`gate`] answers a request with no credential, carrying
/// [`NoCredential`]: 401 `no_credential`; for a browser's page load,
/// [`COLD_BROWSER_PAGE`].
fn refuse(method: &Method, path: &str, headers: &HeaderMap) -> Response {
    let mut res = if page_load(method, path, headers) {
        (
            StatusCode::UNAUTHORIZED,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                // No page frames it, as none frames the shell.
                (header::X_FRAME_OPTIONS, "DENY"),
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
                ),
            ],
            COLD_BROWSER_PAGE,
        )
            .into_response()
    } else {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "no_credential",
            "this needs a credential: ask your agent to open Clax, or run `clax open` (`clax login` for a link)",
        )
        .into_response()
    };
    res.extensions_mut().insert(NoCredential);
    res
}

/// Middleware of a local daemon, before every route: a request that
/// carries no credential reaches only [`open_to_anyone`]'s paths and a
/// site host's routes. A credential is an owner browser session
/// ([`OwnerSession`]) that counts for the request ([`session_counts`])
/// and whose holder holds something under the live grants
/// ([`OwnerSessions::capabilities`]); an
/// `Authorization` the later layers check (the token, while this machine
/// holds the owner's grant, [`OwnerSessions::machine`]; an agent credential
/// of another machine with its `Clax-Signature`, the extension's), the
/// token as `?token=` where a route takes it ([`query_token`]), or a
/// `clax_viewer` cookie
/// naming a viewer the daemon minted (a connected person's among them),
/// unless the request also holds a live session's cookie
/// ([`holds_live_session`]): an owner cookie trumps a viewer cookie, so a
/// browser of the owner's is never answered as a viewer it was before its
/// login, and its page loads, which carry no proof, are refused like those
/// of any browser of the owner's. A
/// request from the extension's origin passes to the extension gateway,
/// which admits it only with a live credential.
/// Anything else is refused ([`refuse`]): reaching the port alone makes
/// no viewer, writes no comment, and sends nothing to an agent. The rule
/// is the same for every address and every kind of request: a session's
/// cookie without its proof is no credential for anything. A hosted daemon's requests pass: its own gate
/// decides ([`crate::hosted::gate`]).
pub async fn gate(State(s): State<AppState>, req: Request, next: Next) -> Response {
    if s.hosted.is_some()
        || req.extensions().get::<crate::host::SiteRequest>().is_some()
        || open_to_anyone(req.uri().path())
        || (req
            .extensions()
            .get::<OwnerSession>()
            .is_some_and(|m| !m.capabilities.is_none())
            && session_counts(req.headers(), req.extensions()))
    {
        return next.run(req).await;
    }
    let h = req.headers();
    // The daemon token proves a request is this machine's own programs';
    // what they may do is the owner's grant to them. Without it the token
    // is no credential, as a session no grant reaches is none.
    let machine = s.owner_sessions.machine().is_all();
    if h.contains_key(header::AUTHORIZATION) {
        return if authorized(h, &s.token, machine) {
            next.run(req).await
        } else {
            ApiError::unauthorized().into_response()
        };
    }
    // A `Clax-Signature` alone is no credential: the layers after this one
    // verify it only for an agent credential's `Authorization`, which
    // passed above.
    if machine && query_token(&req, &s.token) {
        return next.run(req).await;
    }
    // The extension's origin, its preflights included: the extension
    // gateway decides each, and its refusals carry the origin's CORS
    // headers (`crate::extension::gateway`).
    let extension = clax_core::extension::extension_origin(&s.extension_id);
    if h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) == Some(extension.as_str()) {
        return next.run(req).await;
    }
    // A browser of the owner's is the owner, with its proof (above), or no
    // one: a viewer cookie it also holds (one from before its login, which
    // the login could not claim) names no one beside a live session's
    // cookie.
    if let Some(cookie) =
        crate::viewer::read(h).filter(|_| !holds_live_session(h, &s.owner_sessions))
    {
        let named = s
            .store_call(move |st| Ok(st.get_viewer(&cookie)?.is_some()))
            .await;
        match named {
            Ok(true) => return next.run(req).await,
            Ok(false) => {}
            Err(e) => return e.into_response(),
        }
    }
    refuse(req.method(), req.uri().path(), req.headers())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::working::ManualClock;

    #[test]
    fn a_next_path_is_this_daemons_alone() {
        for ok in ["/", "/a/7q3k9mzx2b4t", "/a/x?thread=y#z", "/inbox"] {
            assert!(local_path(ok), "{ok}");
        }
        for bad in [
            "",
            "a",
            "//evil.example/",
            "/\\evil.example",
            "https://evil.example/",
            "/a\n",
            "javascript:alert(1)",
        ] {
            assert!(!local_path(bad), "{bad:?}");
        }
        assert!(!local_path(&format!("/{}", "a".repeat(2048))));
    }

    #[test]
    fn only_a_live_sessions_secret_counts_and_never_a_hash_of_the_token() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let sessions = OwnerSessions::new(clock.clone());
        let live = "cxb_live000000000000000000000000000000000000000";
        sessions.map.write().unwrap().insert(
            sha256_hex(live),
            Live {
                expires: parse("2026-10-30T10:00:00Z").unwrap(),
                proof_sha256: sha256_hex("cxp_proof00000000000000000000000000000000000000"),
                capabilities: Capabilities::All,
            },
        );
        let proof = Some("cxp_proof00000000000000000000000000000000000000");
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        h.insert(
            header::COOKIE,
            "clax_owner_7480=cxb_other00000000000000000000000000000000000000; clax_events_7480=cxb_live000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
        );
        let found = live_session(&h, proof, &sessions).unwrap();
        assert_eq!(
            (found.session, found.owner, found.events),
            (Some(sha256_hex(live)), false, true)
        );
        h.insert(
            header::COOKIE,
            "clax_owner_7480=cxb_live000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
        );
        let found = live_session(&h, proof, &sessions).unwrap();
        assert_eq!((found.owner, found.events), (true, false));
        // Another port's cookie names nothing here.
        h.insert(header::HOST, "localhost:7481".parse().unwrap());
        assert!(live_session(&h, proof, &sessions).is_none());
        clock.advance(24 * 3600);
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        assert!(live_session(&h, proof, &sessions).is_none(), "expired");
    }

    #[test]
    fn a_cookie_without_its_proof_is_no_session() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let sessions = OwnerSessions::new(clock);
        sessions.map.write().unwrap().insert(
            sha256_hex("cxb_live000000000000000000000000000000000000000"),
            Live {
                expires: parse("2026-10-30T10:00:00Z").unwrap(),
                proof_sha256: sha256_hex("cxp_proof00000000000000000000000000000000000000"),
                capabilities: Capabilities::All,
            },
        );
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        h.insert(
            header::COOKIE,
            "clax_owner_7480=cxb_live000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
        );
        for proof in [
            None,
            Some("cxp_other00000000000000000000000000000000000000"),
            Some(""),
            Some("cxb_live000000000000000000000000000000000000000"),
        ] {
            assert!(live_session(&h, proof, &sessions).is_none(), "{proof:?}");
        }
        assert!(
            live_session(
                &h,
                Some("cxp_proof00000000000000000000000000000000000000"),
                &sessions
            )
            .is_some()
        );
    }

    #[test]
    fn the_proof_rides_the_query_on_the_realtime_routes_alone() {
        for (m, p) in [
            (Method::GET, "/api/events"),
            (Method::GET, "/api/stream"),
            (Method::GET, "/api/artifacts/7q3k9mzx2b4t/room"),
            (Method::GET, "/api/artifacts/7q3k9mzx2b4t/live"),
        ] {
            assert!(takes_proof_param(&m, p), "{p}");
        }
        for (m, p) in [
            (Method::POST, "/api/stream"),
            (Method::GET, "/api/token"),
            (Method::GET, "/api/stream/abc"),
            (Method::GET, "/"),
        ] {
            assert!(!takes_proof_param(&m, p), "{m} {p}");
        }
        let h = HeaderMap::new();
        let uri: axum::http::Uri = "/api/events?owner_proof=cxp_q".parse().unwrap();
        assert_eq!(proof_of(&Method::GET, &uri, &h).as_deref(), Some("cxp_q"));
        let uri: axum::http::Uri = "/api/token?owner_proof=cxp_q".parse().unwrap();
        assert_eq!(proof_of(&Method::GET, &uri, &h), None);
    }

    /// A store as a local daemon leaves it once it has started: the
    /// install's grant to the owner issued.
    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap();
        st.ensure_root_grant().unwrap();
        (dir, st)
    }

    /// The sessions the map counts live, and those the store does.
    fn both(sessions: &OwnerSessions, st: &Store) -> (Vec<String>, Vec<String>) {
        let mut map: Vec<String> = sessions.map.read().unwrap().keys().cloned().collect();
        let mut kept: Vec<String> = st
            .live_owner_sessions()
            .unwrap()
            .into_iter()
            .map(|l| l.sha256)
            .collect();
        map.sort();
        kept.sort();
        (map, kept)
    }

    #[test]
    fn a_login_racing_a_logout_leaves_the_store_and_the_map_agreeing() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let sessions = Arc::new(OwnerSessions::load(&st).unwrap());
        for round in 0..200 {
            let opener = {
                let (sessions, st) = (sessions.clone(), st.clone());
                std::thread::spawn(move || sessions.open(&st).unwrap())
            };
            let ender = {
                let (sessions, st) = (sessions.clone(), st.clone());
                std::thread::spawn(move || sessions.end_all(&st, &AuditCtx::DAEMON).unwrap())
            };
            opener.join().unwrap();
            ender.join().unwrap();
            let (map, kept) = both(&sessions, &st);
            assert_eq!(map, kept, "round {round}");
        }
    }

    #[tokio::test]
    async fn a_stream_hears_its_session_end() {
        let (_d, st) = store();
        let sessions = Arc::new(OwnerSessions::load(&st).unwrap());
        let a = sessions.open(&st).unwrap().live.sha256;
        let b = sessions.open(&st).unwrap().live.sha256;
        let ended_a = sessions.ended(a.clone());
        let ended_b = sessions.ended(b.clone());
        tokio::pin!(ended_a, ended_b);
        assert!(futures::poll!(ended_a.as_mut()).is_pending());
        sessions.end(&st, &AuditCtx::DAEMON, &a).unwrap();
        ended_a.await;
        assert!(
            futures::poll!(ended_b.as_mut()).is_pending(),
            "another session's end"
        );
        sessions.end_all(&st, &AuditCtx::DAEMON).unwrap();
        ended_b.await;
        sessions.ended("not-a-session".into()).await;
    }

    #[test]
    fn the_login_page_escapes_what_it_carries() {
        let page = login_page("cxp_a\"b", "clax.owner_proof.k\"1", "/a/x?y=<z>&w", "n0nce");
        assert!(page.contains("data-proof=\"cxp_a&quot;b\""));
        assert!(page.contains("data-next=\"/a/x?y=&lt;z&gt;&amp;w\""));
        assert!(page.contains("<script nonce=\"n0nce\">"));
        assert!(page.contains("\"clax.owner_proof\""));
        assert!(page.contains("data-key=\"clax.owner_proof.k&quot;1\""));
        // The shared rule of which proofs go, its own and the 15 newest
        // others, in the header the daemon reads.
        assert!(page.contains(&format!("P={}", proofs_kept_js())));
        assert!(
            page.contains("o=P(s,d.key,15)"),
            "its own and the 15 newest others"
        );
        assert!(page.contains("{\"x-clax-owner-proof\":ps.join(',')}"));
        assert!(page.contains("\"/api/browser-login/retire\""));
        let csp = login_page_csp("n0nce");
        assert!(csp.contains("script-src 'nonce-n0nce'"));
        assert!(csp.contains("connect-src 'self'"));
    }

    #[test]
    fn the_proof_rule_names_the_storage_key_and_its_order() {
        let js = proofs_kept_js();
        assert!(
            js.starts_with("function(s,skip,n){var K=\"clax.owner_proof\","),
            "{js}"
        );
        assert!(js.contains("k===K||k.indexOf(K+'.')===0"), "{js}");
        assert!(js.contains("o.sort().reverse()"), "newest first: {js}");
        assert!(js.contains("r.length<n"), "at most n: {js}");
        assert!(js.contains("v.indexOf(',')<0"), "{js}");
        assert_eq!(MAX_PROOFS, 16, "web/shell/src/owner-proof.ts MAX_PROOFS");
    }

    #[test]
    fn each_proof_has_a_storage_key_of_its_own_ordered_by_time() {
        let at = |t: &str| parse(t).unwrap();
        let a = proof_storage_key("cxp_a", at("2026-10-29T10:00:00Z"));
        assert!(a.starts_with("clax.owner_proof.001793268000000."), "{a}");
        assert_eq!(a.len(), "clax.owner_proof.".len() + 15 + 1 + 16);
        assert_ne!(a, proof_storage_key("cxp_b", at("2026-10-29T10:00:00Z")));
        assert!(!a.contains("cxp_a"));
        // Newer sorts later as text, the bare key before them all.
        let later = proof_storage_key("cxp_c", at("2026-10-29T10:00:01Z"));
        let mut keys = vec![later.clone(), PROOF_STORAGE_KEY.to_string(), a.clone()];
        keys.sort();
        assert_eq!(keys, [PROOF_STORAGE_KEY.to_string(), a, later]);
    }

    #[test]
    fn any_proof_presented_proves_its_cookie() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let sessions = OwnerSessions::new(clock);
        sessions.map.write().unwrap().insert(
            sha256_hex("cxb_live000000000000000000000000000000000000000"),
            Live {
                expires: parse("2026-10-30T10:00:00Z").unwrap(),
                proof_sha256: sha256_hex("cxp_proof00000000000000000000000000000000000000"),
                capabilities: Capabilities::All,
            },
        );
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        h.insert(
            header::COOKIE,
            "clax_owner_7480=cxb_live000000000000000000000000000000000000000"
                .parse()
                .unwrap(),
        );
        // Two logins at once: this browser kept one's cookie and holds
        // both proofs, in either order.
        for raw in [
            "cxp_other00000000000000000000000000000000000000,cxp_proof00000000000000000000000000000000000000",
            "cxp_proof00000000000000000000000000000000000000, cxp_other00000000000000000000000000000000000000",
            ",cxp_proof00000000000000000000000000000000000000",
        ] {
            assert!(live_session(&h, Some(raw), &sessions).is_some(), "{raw}");
        }
        assert!(live_session(&h, Some("cxp_other00000000000000000000000000000000000000,cxp_x000000000000000000000000000000000000000000"), &sessions).is_none());
        // Past MAX_PROOFS, nothing more is read.
        let many = format!(
            "{}cxp_proof00000000000000000000000000000000000000",
            "cxp_x000000000000000000000000000000000000000000,".repeat(MAX_PROOFS)
        );
        assert!(live_session(&h, Some(&many), &sessions).is_none());
        assert_eq!(
            presented("a, b,,c").collect::<Vec<_>>(),
            ["a", "b", "", "c"]
        );
    }

    /// A token-shaped secret: `prefix`, `word`, and `0`s up to 43 characters.
    fn shaped(prefix: &str, word: &str) -> String {
        format!("{prefix}{word}{}", "0".repeat(43 - word.len()))
    }

    #[test]
    fn the_earliest_proof_presented_picks_the_session_among_live_cookies() {
        // A server on another port planted the owner's older live cookie C1
        // on a longer path, so the browser sends it first; the login's page
        // presents its own proof p2 first.
        let sessions = OwnerSessions::new(Arc::new(ManualClock::at("2026-10-29T10:00:00Z")));
        let (c1, c2, p1, p2) = (
            shaped("cxb_", "c1"),
            shaped("cxb_", "c2"),
            shaped("cxp_", "p1"),
            shaped("cxp_", "p2"),
        );
        for (c, p) in [(&c1, &p1), (&c2, &p2)] {
            sessions.map.write().unwrap().insert(
                sha256_hex(c),
                Live {
                    expires: parse("2026-10-30T10:00:00Z").unwrap(),
                    proof_sha256: sha256_hex(p),
                    capabilities: Capabilities::All,
                },
            );
        }
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        h.insert(
            header::COOKIE,
            format!("clax_owner_7480={c1}; clax_owner_7480={c2}")
                .parse()
                .unwrap(),
        );
        let found = live_session(&h, Some(&format!("{p2},{p1}")), &sessions).unwrap();
        assert_eq!(found.session, Some(sha256_hex(&c2)));
        let found = live_session(&h, Some(&format!("{p1},{p2}")), &sessions).unwrap();
        assert_eq!(found.session, Some(sha256_hex(&c1)));
    }

    #[test]
    fn an_oversized_request_costs_a_bounded_number_of_hashes() {
        let sessions = OwnerSessions::new(Arc::new(ManualClock::at("2026-10-29T10:00:00Z")));
        let (live, proof) = (shaped("cxb_", "live"), shaped("cxp_", "proof"));
        sessions.map.write().unwrap().insert(
            sha256_hex(&live),
            Live {
                expires: parse("2026-10-30T10:00:00Z").unwrap(),
                proof_sha256: sha256_hex(&proof),
                capabilities: Capabilities::All,
            },
        );
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:7480".parse().unwrap());
        // Thousands of session-shaped cookies of no session, long values of
        // neither form, and the live one last.
        let mut cookie: Vec<String> = (0..5000)
            .map(|i| format!("clax_owner_7480={}", shaped("cxb_", &i.to_string())))
            .collect();
        cookie.push(format!("clax_owner_7480=cxb_{}", "x".repeat(12_000)));
        cookie.push(format!("clax_owner_7480={live}"));
        h.insert(header::COOKIE, cookie.join("; ").parse().unwrap());
        let mut proofs: Vec<String> = (0..20)
            .map(|_| format!("cxp_{}", "y".repeat(12_000)))
            .collect();
        proofs.push(proof.clone());
        let raw = proofs.join(",");
        let mut calls = 0usize;
        let found = live_session_hashing(&h, Some(&raw), &sessions, &mut |s: &str| {
            calls += 1;
            sha256_hex(s)
        });
        // The live cookie is past the cap and the right proof past MAX_PROOFS:
        // no session, at the cost of the capped cookies and no proof at all.
        assert!(found.is_none(), "{found:?}");
        assert!(
            calls <= 2 * MAX_SESSION_COOKIES + MAX_PROOFS,
            "{calls} hashes"
        );
        // A browser's request: one cookie, its proof among a few.
        h.insert(
            header::COOKIE,
            format!("clax_owner_7480={live}").parse().unwrap(),
        );
        let raw = format!("{},{proof}", shaped("cxp_", "old"));
        let mut calls = 0usize;
        let found = live_session_hashing(&h, Some(&raw), &sessions, &mut |s: &str| {
            calls += 1;
            sha256_hex(s)
        });
        assert!(found.is_some());
        assert_eq!(calls, 3, "the cookie and each proof once");
    }

    #[test]
    fn retiring_ends_the_presented_sessions_but_the_callers() {
        let (_d, st) = store();
        let sessions = OwnerSessions::load(&st).unwrap();
        let old = sessions.open(&st).unwrap();
        let racing = sessions.open(&st).unwrap();
        let now = sessions.open(&st).unwrap();
        let other_browser = sessions.open(&st).unwrap();
        let ended = sessions
            .retire(
                &st,
                &AuditCtx::DAEMON,
                &now.live.sha256,
                &[
                    now.proof.expose(),
                    old.proof.expose(),
                    racing.proof.expose(),
                    "cxp_gone",
                ],
            )
            .unwrap();
        assert_eq!(ended, 2);
        assert!(sessions.is_live(&now.live.sha256));
        assert!(
            sessions.is_live(&other_browser.live.sha256),
            "a proof not presented"
        );
        assert!(!sessions.is_live(&old.live.sha256));
        assert!(!sessions.is_live(&racing.live.sha256));
        let (map, kept) = both(&sessions, &st);
        assert_eq!(map, kept);
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn an_expired_session_leaves_the_map_at_the_next_login() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let st = Store::open_with_clock(&clax_core::Home::at(dir.path().join("ax")), clock.clone())
            .unwrap();
        st.ensure_root_grant().unwrap();
        let sessions = OwnerSessions::load(&st).unwrap();
        let first = sessions.open(&st).unwrap();
        assert_eq!(sessions.len(), 1);
        clock.advance(OWNER_SESSION_TTL_SECS + 1);
        let second = sessions.open(&st).unwrap();
        assert_eq!(sessions.len(), 1, "the expired one left");
        assert!(!sessions.is_live(&first.live.sha256));
        assert!(sessions.is_live(&second.live.sha256));
        assert_eq!(
            both(&sessions, &st),
            (vec![second.live.sha256.clone()], vec![second.live.sha256])
        );
    }

    #[test]
    fn the_session_cookies_are_http_only_and_scoped() {
        let s = Secret::new("cxb_x".to_string());
        let c: Vec<String> = session_cookies("localhost:7480", &s)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert_eq!(c.len(), 3);
        assert!(c[0].starts_with("clax_owner_7480=cxb_x; Path=/;"));
        assert!(c[1].starts_with("clax_events_7480=cxb_x; Path=/api/events;"));
        assert!(c[2].starts_with("clax_events_7480=cxb_x; Path=/api/stream;"));
        assert!(c.iter().all(|c| c.contains("HttpOnly")));
        assert!(c[0].ends_with("SameSite=Lax"));
        assert!(c[1..].iter().all(|c| c.ends_with("SameSite=Strict")));
    }

    #[test]
    fn anyone_reaches_only_the_open_paths() {
        for p in [
            "/healthz",
            "/_clax/shell/app.js",
            "/login",
            "/connect/b/abc",
            "/join/abc",
            "/api/grants",
            "/api/grants/g1/continue",
        ] {
            assert!(open_to_anyone(p), "{p}");
        }
        for p in [
            "/",
            "/a/7q3k9mzx2b4t",
            "/api/token",
            "/api/viewers/me",
            "/api/grantsx",
            "/login/x",
            "/mcp",
        ] {
            assert!(!open_to_anyone(p), "{p}");
        }
    }

    /// A session's secrets prove which holder asks; what it may do is its
    /// grants'. With the grant gone the same cookie and proof are no
    /// session at all, from the moment the revoke returns.
    #[test]
    fn a_session_no_grant_reaches_is_no_session() {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open(&home).unwrap();
        st.ensure_root_grant().unwrap();
        let sessions = Arc::new(OwnerSessions::load(&st).unwrap());
        sessions.follow(&st);
        let a = sessions.open(&st).unwrap();
        let b = sessions.open(&st).unwrap();
        let proves = |o: &OpenedOwnerSession| sessions.proves(&o.live.sha256, o.proof.expose());
        assert!(proves(&a) && proves(&b));
        assert!(sessions.capabilities(&a.live.sha256).is_all());
        // The owner's grant to one browser revoked: that browser alone,
        // with no one telling the sessions to look again.
        let to_a = st
            .live_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.receiver == Party::Browser(a.live.sha256.clone()))
            .unwrap();
        assert!(st.revoke_access_grant(&AuditCtx::DAEMON, &to_a.id).unwrap());
        assert!(!proves(&a) && !sessions.is_live(&a.live.sha256));
        assert!(sessions.capabilities(&a.live.sha256).is_none());
        assert!(proves(&b));
        // A daemon that starts then loads the one that stands.
        let again = OwnerSessions::load(&st).unwrap();
        assert!(!again.is_live(&a.live.sha256) && again.is_live(&b.live.sha256));
    }

    /// The daemon token says a request is this machine's own programs';
    /// what they may do is the owner's grant to them, read with the
    /// sessions'.
    #[test]
    fn the_machine_and_the_frame_hold_what_the_owner_granted_them() {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open(&home).unwrap();
        let sessions = Arc::new(OwnerSessions::load(&st).unwrap());
        sessions.follow(&st);
        assert!(sessions.machine().is_none() && sessions.frame().is_none());
        let token = "t0k3n";
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        assert!(!authorized(&h, token, sessions.machine().is_all()));
        // The daemon's first start: the grants are issued, and heard of.
        st.ensure_root_grant().unwrap();
        assert!(sessions.machine().is_all() && sessions.frame().is_all());
        assert!(authorized(&h, token, sessions.machine().is_all()));
        // The frame's grant revoked: the frame alone.
        let to_frame = st
            .live_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.receiver == Party::AppFrame)
            .unwrap();
        assert!(
            st.revoke_access_grant(&AuditCtx::DAEMON, &to_frame.id)
                .unwrap()
        );
        assert!(sessions.frame().is_none() && sessions.machine().is_all());
    }

    /// On a home no daemon has started on, a session holds nothing: the
    /// owner has no grant to give from.
    #[test]
    fn a_session_holds_nothing_before_the_install_grants_the_owner() {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open(&home).unwrap();
        let sessions = Arc::new(OwnerSessions::load(&st).unwrap());
        sessions.follow(&st);
        let a = sessions.open(&st).unwrap();
        assert!(!sessions.proves(&a.live.sha256, a.proof.expose()));
        st.ensure_root_grant().unwrap();
        assert!(sessions.proves(&a.live.sha256, a.proof.expose()));
    }

    /// Whether a request may be a session's is one rule: no agent
    /// credential of another machine, from this machine, no foreign
    /// `Origin`. The page that started it, what it is for, its method and
    /// its address are no part of it.
    #[test]
    fn whether_a_session_counts_is_one_rule_for_every_request() {
        let sites = [
            None,
            Some("none"),
            Some("same-origin"),
            Some("same-site"),
            Some("cross-site"),
        ];
        let intents = [
            (Some("navigate"), Some("document")),
            (Some("navigate"), Some("iframe")),
            (Some("cors"), Some("empty")),
            (None, None),
        ];
        let origins = [
            None,
            Some("http://localhost:7480"),
            Some("http://evil.example"),
        ];
        let mut asked = 0;
        for site in sites {
            for (mode, dest) in intents {
                for origin in origins {
                    for grant in [false, true] {
                        for peer in ["127.0.0.1:50000", "192.168.1.30:50000"] {
                            let mut h = HeaderMap::new();
                            h.insert(header::HOST, "localhost:7480".parse().unwrap());
                            let mut put = |k: &'static str, v: Option<&str>| {
                                if let Some(v) = v {
                                    h.insert(k, v.parse().unwrap());
                                }
                            };
                            put("sec-fetch-site", site);
                            put("sec-fetch-mode", mode);
                            put("sec-fetch-dest", dest);
                            put("origin", origin);
                            put("authorization", grant.then_some("Clax-Grant g"));
                            let mut x = axum::http::Extensions::new();
                            x.insert(axum::extract::ConnectInfo(crate::auth::Conn {
                                peer: peer.parse().unwrap(),
                                local: "127.0.0.1:7480".parse().unwrap(),
                            }));
                            asked += 1;
                            assert_eq!(
                                session_counts(&h, &x),
                                !grant
                                    && peer.starts_with("127.")
                                    && origin != Some("http://evil.example"),
                                "site={site:?} mode={mode:?} dest={dest:?} origin={origin:?} grant={grant} peer={peer}"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(asked, 5 * 4 * 3 * 2 * 2);
    }
}
