//! A clax's shell object's gate for the app host's requests a browser
//! makes of its clax (the access design of 2026-12-17: objects accept
//! tickets, never the long-lived session cookie). On the Worker the clax's
//! shell object runs a server of the clax's own ([`AppState::ticket_gate`]
//! set) that answers its presence, its live socket, its own stream and the
//! reads of its versions, files and assets; every request it takes passes
//! [`layer`] first.
//!
//! - **The ticket.** The request carries the instance's ticket for the
//!   browser's session: header [`TICKET_HEADER`], or, on a WebSocket
//!   opening (which a browser cannot give headers), query parameter
//!   [`TICKET_QUERY`]. Its cookies are dropped, and `Authorization` is
//!   refused: the server takes no other credential. No ticket, or one that
//!   does not verify, is 401 `unauthorized`.
//! - **The pass.** The clax's access store decides the ticket as it decides
//!   a site's (`AccessOp::PassForTicket`, rules 5 and 6): a session's first
//!   pass at the clax is recorded at the instance first, through the
//!   server's [`crate::clax_link::InstanceLink::first_pass`], which also
//!   admits the session's holder to the clax's copies
//!   (`crate::access_notices::record_first_pass`). No pass (the clax
//!   admits no such person, the session ended) is 404 `not_found`, as a
//!   route answers for a clax its caller may not read.
//! - **The session.** The pass's session is found in the clax's copy by its
//!   audit ID, its row key the session the routes see
//!   ([`TicketSession`], which `crate::hosted::gate` takes in place of a
//!   cookie). A copy that holds no row of it (its holder admitted before
//!   this server took copies) asks the instance to record the pass again,
//!   which admits and sends the rows; still none is 404.
//!
//! # Streams and sockets
//!
//! A stream or socket opened through the gate lives on after its request,
//! so the gate keeps the pass of each session it let in ([`HeldPasses`]).
//! When the clax's access store raised its generation or ended a session
//! (a share removed or lowered, the link turned off, a person removed or
//! their rights narrowed, a sign-out), the host checks every held session
//! again by the same rules a site's sockets follow ([`recheck`]): its pass
//! is renewed without a ticket (`ToShell::Renew`, rules 10 and 11), and a
//! session whose renewal is refused (it ended, its holder no longer reads
//! the clax, or its proof is older than `clax_core::access::REPROOF_S`)
//! is ended there: its streams and sockets close, and the browser opens
//! them again with a fresh ticket if it still may.

use crate::access_host::{AccessOp, AccessReply, WireHolder, WireIssue};
use crate::access_notices::FirstPass;
use crate::error::ApiError;
use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use clax_core::access::messages::{ToApp, ToShell};
use clax_core::{ArtifactId, CoreError};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// The header a request carries its ticket in.
pub const TICKET_HEADER: &str = "x-clax-ticket";

/// The query parameter a WebSocket opening carries its ticket in.
pub const TICKET_QUERY: &str = "ticket";

/// Request extension: the session a request's ticket proved at this clax
/// ([`layer`]). It is only ever inserted in process: no header makes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketSession {
    /// The browser session's row key (its cookie's SHA-256).
    pub sha256: String,
    /// The pass's holder.
    pub holder: WireHolder,
}

/// The pass of each session the gate let in, by the session's row key:
/// what [`recheck`] renews. Each request through the gate puts its
/// session's newest pass. The renewals asked and not answered yet are
/// kept by pass, each with the rechecks waiting on its answer
/// ([`HeldPasses::renew`]: rule 11, one ask at a time for a pass).
#[derive(Debug, Default)]
pub struct HeldPasses {
    held: Mutex<HashMap<String, String>>,
    asking: Mutex<HashMap<String, Vec<Waiter>>>,
}

/// A recheck waiting on another's renewal of the same pass: the renewed
/// pass, `None` when it was refused, or why the ask failed.
type Waiter = tokio::sync::oneshot::Sender<std::result::Result<Option<String>, String>>;

/// A renewal of `pass` in flight ([`HeldPasses::renew`]): while it lives
/// the pass is asked; dropped without an answer (the ask failed, or its
/// future was dropped), its waiters hear that no answer came.
struct Asking<'a> {
    passes: &'a HeldPasses,
    pass: &'a str,
}

impl Asking<'_> {
    /// The rechecks waiting on this ask, the ask no longer in flight.
    fn waiters(&self) -> Vec<Waiter> {
        lock(&self.passes.asking)
            .remove(self.pass)
            .unwrap_or_default()
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        // Their senders dropped: each waiter hears no answer.
        drop(self.waiters());
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl HeldPasses {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        lock(&self.held)
    }

    /// Rule 11's one ask at a time for a pass: `pass`'s renewal (`None`
    /// when refused), waiting for the ask already in flight for it when
    /// there is one, else asking it now by `ask`.
    ///
    /// # Errors
    /// The ask's, its own or the one it waited for: nothing was renewed or
    /// refused.
    pub async fn renew<F, Fut>(&self, pass: &str, ask: F) -> clax_core::Result<Option<String>>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = clax_core::Result<Option<String>>>,
    {
        let joined = {
            let mut asking = lock(&self.asking);
            match asking.get_mut(pass) {
                Some(waiting) => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    waiting.push(tx);
                    Some(rx)
                }
                None => {
                    asking.insert(pass.to_string(), Vec::new());
                    None
                }
            }
        };
        if let Some(rx) = joined {
            return match rx.await {
                Ok(Ok(renewed)) => Ok(renewed),
                Ok(Err(e)) => Err(CoreError::Io(std::io::Error::other(e))),
                Err(_) => Err(CoreError::TaskFailed),
            };
        }
        let in_flight = Asking { passes: self, pass };
        let answer = ask().await;
        for w in in_flight.waiters() {
            let _ = w.send(match &answer {
                Ok(renewed) => Ok(renewed.clone()),
                Err(e) => Err(e.to_string()),
            });
        }
        answer
    }

    /// Keeps `pass` as session `sha256`'s.
    pub fn put(&self, sha256: &str, pass: &str) {
        self.lock().insert(sha256.to_string(), pass.to_string());
    }

    /// The pass kept for session `sha256`.
    pub fn get(&self, sha256: &str) -> Option<String> {
        self.lock().get(sha256).cloned()
    }

    /// Keeps only the sessions of `held`.
    pub fn retain(&self, held: &HashSet<String>) {
        self.lock().retain(|k, _| held.contains(k));
    }
}

/// The ticket `req` carries: its [`TICKET_HEADER`], else, on a WebSocket
/// opening, its [`TICKET_QUERY`] parameter.
pub fn ticket_of(req: &Request) -> Option<String> {
    if let Some(t) = req
        .headers()
        .get(TICKET_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        return Some(t.to_string());
    }
    let upgrade = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if !upgrade {
        return None;
    }
    url::form_urlencoded::parse(req.uri().query()?.as_bytes())
        .find(|(k, _)| k == TICKET_QUERY)
        .map(|(_, v)| v.into_owned())
}

/// The clax a request's path names: `/api/artifacts/<ID>/…`.
fn clax_of(path: &str) -> Option<ArtifactId> {
    let mut segs = path.trim_start_matches('/').split('/');
    match (segs.next(), segs.next(), segs.next()) {
        (Some("api"), Some("artifacts"), Some(id)) => ArtifactId::parse(id).ok(),
        _ => None,
    }
}

/// How a ticket was decided.
enum Decided {
    /// A session's pass.
    Pass { pass: String, holder: WireHolder },
    /// The ticket does not verify.
    BadTicket,
    /// No pass.
    Refused,
}

/// What `reply` issued.
fn decided(reply: AccessReply) -> Decided {
    match (reply.issue, reply.holder) {
        (Some(WireIssue::Pass { pass }), Some(holder)) => Decided::Pass { pass, holder },
        (Some(WireIssue::Refused { why }), _) if why.starts_with("Ticket(") => Decided::BadTicket,
        _ => Decided::Refused,
    }
}

/// Records the session's first pass at `aid` at the instance, which admits
/// its holder to the clax's copies.
async fn first_pass(
    s: &AppState,
    aid: &ArtifactId,
    session: String,
    person: String,
) -> clax_core::Result<crate::access_notices::WireRecorded> {
    let link = s.instance_link.clone().ok_or(CoreError::NotFound)?;
    link.first_pass(FirstPass {
        artifact: aid.as_str().to_string(),
        session,
        person,
    })
    .await
}

/// Decides `ticket` at clax `aid` (see the module docs' The pass).
async fn decide(s: &AppState, aid: &ArtifactId, ticket: &str) -> clax_core::Result<Decided> {
    let op = AccessOp::PassForTicket {
        ticket: ticket.to_string(),
    };
    let reply = s.access.call(aid, op).await?;
    let (session, person) = match &reply.issue {
        Some(WireIssue::AskInstance { session, person }) => (session.clone(), person.clone()),
        _ => return Ok(decided(reply)),
    };
    let answer = first_pass(s, aid, session, person).await?;
    let op = AccessOp::FirstPassRecorded {
        ticket: ticket.to_string(),
        answer,
    };
    Ok(decided(s.access.call(aid, op).await?))
}

/// The row key of session `holder` in this server's copy, asking the
/// instance to admit its holder once when the copy holds none.
async fn row_of(
    s: &AppState,
    aid: &ArtifactId,
    holder: &WireHolder,
) -> clax_core::Result<Option<String>> {
    let lookup = |session: String| {
        s.store
            .call(move |st| st.access_browser_session_sha(&session))
    };
    if let Some(sha) = lookup(holder.session.clone()).await? {
        return Ok(Some(sha));
    }
    let answer = first_pass(s, aid, holder.session.clone(), holder.person.clone()).await?;
    if !answer.recorded {
        return Ok(None);
    }
    lookup(holder.session.clone()).await
}

/// The gate (see the module docs): a request on a server with
/// [`AppState::ticket_gate`] passes only with a ticket that gets a pass at
/// the clax its path names; any other server's pass untouched.
pub async fn layer(State(s): State<AppState>, req: Request, next: Next) -> Response {
    if !s.ticket_gate {
        return next.run(req).await;
    }
    // On the heap: the gate's work stays out of every request's stack.
    Box::pin(gated(s, req, next)).await
}

/// [`layer`]'s work on a server with [`AppState::ticket_gate`].
async fn gated(s: AppState, mut req: Request, next: Next) -> Response {
    req.headers_mut().remove(header::COOKIE);
    if req.headers().contains_key(header::AUTHORIZATION) {
        return ApiError::unauthorized().into_response();
    }
    let Some(aid) = clax_of(req.uri().path()) else {
        return ApiError::not_found().into_response();
    };
    let Some(ticket) = ticket_of(&req) else {
        return ApiError::unauthorized().into_response();
    };
    // The hosts' calls are not `Send` on wasm32: on a task of its own.
    let (st, id) = (s.clone(), aid.clone());
    let found = clax_rt::spawn(async move {
        let (pass, holder) = match decide(&st, &id, &ticket).await? {
            Decided::Pass { pass, holder } => (pass, holder),
            Decided::BadTicket => return Ok(Err(ApiError::unauthorized())),
            Decided::Refused => return Ok(Err(ApiError::not_found())),
        };
        Ok(match row_of(&st, &id, &holder).await? {
            Some(sha) => Ok((sha, pass, holder)),
            None => Err(ApiError::not_found()),
        })
    })
    .await
    .map_err(|_| CoreError::TaskFailed)
    .and_then(|r| r);
    let (sha256, pass, holder) = match found {
        Ok(Ok(f)) => f,
        Ok(Err(e)) => return e.into_response(),
        Err(CoreError::NotFound) => return ApiError::not_found().into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    s.held_passes.put(&sha256, &pass);
    req.extensions_mut()
        .insert(TicketSession { sha256, holder });
    next.run(req).await
}

/// Checks again each session of `held` (row keys) at clax `aid` (see the
/// module docs' Streams and sockets): the sessions to end, whose pass was
/// not renewed. The passes of sessions not in `held` are let go.
///
/// # Errors
/// The access host's: nothing is ended then, and the next check tries
/// again.
pub async fn recheck(
    s: &AppState,
    aid: &ArtifactId,
    held: &HashSet<String>,
) -> clax_core::Result<HashSet<String>> {
    s.held_passes.retain(held);
    let mut gone = HashSet::new();
    for sha in held {
        let Some(pass) = s.held_passes.get(sha) else {
            // Let in by no ticket here: nothing to renew it by.
            gone.insert(sha.clone());
            continue;
        };
        // A recheck of another change that is renewing this pass already
        // answers this one (rule 11).
        let renewed = s
            .held_passes
            .renew(&pass, || async {
                let op = AccessOp::App {
                    messages: vec![ToShell::Renew {
                        pass: pass.clone(),
                        generation: 0,
                    }],
                };
                let reply = s.access.call(aid, op).await?;
                Ok(reply
                    .to_app
                    .into_iter()
                    .find_map(|m| match m {
                        ToApp::Renewed(r) if r.pass == pass => Some(r.renewed),
                        _ => None,
                    })
                    .flatten())
            })
            .await?;
        match renewed {
            Some(p) => s.held_passes.put(sha, &p),
            None => {
                gone.insert(sha.clone());
            }
        }
    }
    Ok(gone)
}

/// After a change of clax `aid`'s access that raised its generation or
/// ended a session, on a server with [`AppState::ticket_gate`]: ends the
/// streams and sockets of each session [`recheck`] finds no longer reads
/// it. Any other server holds no passes, and is left alone.
///
/// # Errors
/// [`recheck`]'s.
pub async fn end_lost(s: &AppState, aid: &ArtifactId) -> clax_core::Result<()> {
    if !s.ticket_gate {
        return Ok(());
    }
    let held: HashSet<String> = s.session_ends.held().into_iter().collect();
    let gone = recheck(s, aid, &held).await?;
    if !gone.is_empty() {
        s.session_ends.end(&gone);
    }
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn req(uri: &str, headers: &[(&str, &str)]) -> Request {
        let mut b = axum::http::Request::builder().uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.body(axum::body::Body::empty()).unwrap()
    }

    #[test]
    fn a_ticket_rides_its_header_or_a_websocket_openings_query_alone() {
        let p = "/api/artifacts/abcdefghjkmn/stream";
        assert_eq!(
            ticket_of(&req(p, &[(TICKET_HEADER, "t1")])).as_deref(),
            Some("t1")
        );
        let ws = format!("{p}?last_event_id=x&ticket=t2");
        assert_eq!(
            ticket_of(&req(&ws, &[("upgrade", "websocket")])).as_deref(),
            Some("t2")
        );
        assert_eq!(ticket_of(&req(&ws, &[])), None, "not on a plain request");
        assert_eq!(ticket_of(&req(p, &[("upgrade", "websocket")])), None);
    }

    #[test]
    fn the_clax_is_the_one_its_path_names() {
        assert_eq!(
            clax_of("/api/artifacts/abcdefghjkmn/versions/2").map(|a| a.as_str().to_string()),
            Some("abcdefghjkmn".to_string())
        );
        assert!(clax_of("/api/stream").is_none());
        assert!(clax_of("/api/artifacts/NOT-AN-ID/presence").is_none());
    }

    #[test]
    fn held_passes_keep_what_is_held_alone() {
        let h = HeldPasses::default();
        h.put("a", "p1");
        h.put("b", "p2");
        h.put("a", "p3");
        h.retain(&HashSet::from(["a".to_string()]));
        assert_eq!(h.get("a").as_deref(), Some("p3"));
        assert_eq!(h.get("b"), None);
    }

    /// Rule 11: two rechecks renewing one held pass at once make one ask,
    /// and both take its answer; a failed ask fails its waiters too, so
    /// neither ends a session it could not check.
    #[tokio::test]
    async fn rechecks_renewing_one_pass_share_one_ask() {
        let h = std::sync::Arc::new(HeldPasses::default());
        let asks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let release = std::sync::Arc::new(tokio::sync::Notify::new());
        let renew = |answer: clax_core::Result<Option<String>>| {
            let (h, asks, release) = (h.clone(), asks.clone(), release.clone());
            tokio::spawn(async move {
                h.renew("p1", || async move {
                    asks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    release.notified().await;
                    answer
                })
                .await
            })
        };
        let waiting = |h: &HeldPasses| lock(&h.asking).get("p1").map_or(0, Vec::len);
        for (answer, expect) in [
            (Ok(Some("p2".to_string())), Some(Some("p2".to_string()))),
            (Err(CoreError::TaskFailed), None),
        ] {
            asks.store(0, std::sync::atomic::Ordering::SeqCst);
            let first = renew(answer);
            while asks.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            let second = renew(Ok(Some("other".to_string())));
            while waiting(&h) == 0 && !second.is_finished() {
                tokio::task::yield_now().await;
            }
            release.notify_one();
            let (first, second) = (first.await.unwrap(), second.await.unwrap());
            assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), 1, "one ask");
            assert_eq!(first.as_ref().ok().cloned(), expect);
            assert_eq!(second.as_ref().ok().cloned(), expect);
            assert!(lock(&h.asking).is_empty(), "nothing left in flight");
        }
    }
}
