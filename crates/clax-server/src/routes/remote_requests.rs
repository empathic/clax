//! Connection requests (spec 2026-10-29-remote-instances §3): an agent of
//! the owner's asks that this home connect to a Clax instance; the owner
//! answers in their browser, and a Connect runs the owner's own device
//! sign-in ([`super::remotes::start_add`]), approved on the remote. The
//! store keeps the rules ([`clax_store::remote_requests`]).
//!
//! - `POST /api/remotes/requests {url, reason?}` (an agent of the owner's
//!   with a session registered here) → 201 `{status: "open", request,
//!   user_code?}` for a new request (the owner is told, once: the
//!   gallery's inbox, in the asking agent's thread when it was working in
//!   one), 200 `{status: "open", request, user_code?}` for one it joined.
//!   `user_code` is the code the instance's approval page will show, for
//!   the agent to tell the person: an open request's ask starts the
//!   device sign-in there when none lives ([`code_for_ask`]), which
//!   nothing polls until the owner answers Connect. 200 `{status:
//!   "connected", remote}` (the remote's ID), 200 `{status: "muted"}`, 200
//!   `{status: "not_now", until}`. 403 `session_required` without a live session,
//!   422 `not_a_clax` for an origin whose discovery names no Clax, 429
//!   `too_many_requests` past three new requests of the session in a day.
//! - `GET /api/remotes/requests/<id>?wait=<s>` (the owner or the owner's
//!   agents) → `{request_id, status, origin, name, remote?, user_code?,
//!   waited_s, call_again}` as soon as the request is not open, or after
//!   `wait` seconds (at most [`MAX_WAIT_SECS`]), or when the daemon stops. A poll
//!   that finds as many polls waiting on the request as may answers at
//!   once, with `retry_after_s`.
//! - `POST /api/remotes/requests/<id>/answer {answer}` (the owner's
//!   browser alone, M20): `connect` → `{request, verification_url,
//!   user_code, expires_at, return_to_kept}`, the sign-in for the shell to
//!   open (the one the ask started while it lives, else a new one), which
//!   the daemon then polls itself ([`drive`]) until it ends;
//!   `return_to_kept` says whether the approval page sends the person back
//!   to the request's own page here (`/inbox?connect=<id>`); `not_now` and
//!   `never` → `{request}`. 409 `request_closed` with `request` for one no
//!   longer open. Not now and Never drop the ask's sign-in. While an agent
//!   of the owner's is live and passkeys are required, the answer waits
//!   for a confirmation made with a passkey (202 `confirmation_pending`,
//!   [`clax_http::confirm`]), as every decision that matters does.
//! - `GET /api/remotes/mutes` (the owner) → `{mutes: [{origin, muted_at}]}`;
//!   `DELETE /api/remotes/mutes/<origin>` (the owner's browser) →
//!   `{origin, unmuted}`.
//!
//! A hosted daemon has no remotes: every route answers 404 there.

use super::artifacts::{body, path};
use super::remotes::{
    keep_sign_in, local_only, owner_only, return_address, sign_in_view, start_add,
};
use crate::public::{self, SignIn};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use clax_core::audit::AuditCtx;
use clax_http::agent::DeniedToGrants;
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::confirm::{Confirming, Decision, require_confirmation};
use clax_http::error::ApiError;
use clax_http::identity::Identity;
use clax_http::remote_drivers::Premade;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_rt::time::Instant;
use clax_store::remote_requests::{Answer, Ask, Asked, Request, Status};
use clax_store::remotes::Remote;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// Longest `wait` of a request poll, in seconds.
pub const MAX_WAIT_SECS: u64 = clax_core::remote::REQUEST_MAX_WAIT_SECS;

/// When a poll that found every wait on its request taken should call
/// again, in seconds (its answer's `retry_after_s`).
pub const RETRY_AFTER_S: u64 = clax_core::remote::REQUEST_RETRY_AFTER_S;

/// The longest reason kept, in characters.
const MAX_REASON_CHARS: usize = 500;

/// A request as an agent sees it: its instance, its state, and how many
/// sessions asked; never another session's URL or reason.
fn for_agent(r: &Request) -> Value {
    json!({
        "id": r.id,
        "origin": r.origin,
        "name": r.name,
        "status": r.status,
        "created_at": r.created_at,
        "expires_at": r.expires_at,
        "answered_at": r.answered_at,
        "askers": r.askers.len(),
    })
}

fn session_required(why: &str) -> ApiError {
    ApiError::forbidden(
        "session_required",
        format!("asking to connect a Clax instance needs an agent session registered here: {why}"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskBody {
    /// A URL on the instance (the page the agent wants to work on), or its
    /// bare origin.
    url: String,
    /// Why, in the agent's words, shown to the person.
    #[serde(default)]
    reason: Option<String>,
}

/// The instance `raw` names: its origin, normalized as remotes keep it,
/// and the URL to show (none for a bare origin).
fn instance_of(raw: &str) -> Result<(String, Option<String>), ApiError> {
    let raw = raw.trim();
    let with_scheme = public::with_scheme(raw);
    let u = url::Url::parse(&with_scheme).map_err(|_| {
        ApiError::bad_request("invalid_url", format!("'{raw}' is not a URL or an origin"))
    })?;
    let origin = public::origin_of(&u.origin().ascii_serialization()).map_err(|_| {
        not_a_clax(&format!(
            "{raw} is not on an https origin (or http on this machine)"
        ))
    })?;
    let shown = (u.path() != "/" || u.query().is_some()).then(|| with_scheme.clone());
    Ok((origin, shown))
}

fn not_a_clax(message: &str) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "not_a_clax", message)
}

/// `POST /api/remotes/requests`, as the module comment says.
pub async fn ask(
    State(s): State<AppState>,
    d: DeniedToGrants,
    audit: DeferredAudit,
    req: Result<Json<AskBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    local_only(&s)?;
    let sid = match d.caller(&s).await? {
        Caller::OwnerAgent { session: Some(sid) } => sid,
        Caller::OwnerAgent { session: None } | Caller::Owner { browser: false } => {
            return Err(session_required("send X-Clax-Session"));
        }
        Caller::Anonymous => return Err(ApiError::unauthorized()),
        _ => {
            return Err(ApiError::forbidden(
                "forbidden",
                "only the owner's agents ask to connect a Clax instance; the owner connects one with Connect in Clax or `clax remote add`",
            ));
        }
    };
    let b = body(req)?;
    let reason = b
        .reason
        .map(|r| r.trim().chars().take(MAX_REASON_CHARS).collect::<String>())
        .filter(|r| !r.is_empty());
    let (origin, url) = instance_of(&b.url)?;
    let id = sid.clone();
    let live = s
        .store_call(move |st| Ok(st.get_session(&id)?.is_some_and(|x| x.ended_at.is_none())))
        .await?;
    if !live {
        return Err(session_required("no live session has this ID"));
    }
    // A connected, muted, held-off or capped ask is answered before any
    // request leaves for the origin.
    let (o, id) = (origin.clone(), sid.clone());
    if let Some(early) = s
        .store_call(move |st| st.remote_ask_answer(&o, &id))
        .await?
    {
        return asked(early, None);
    }
    // The gate before the person hears anything: a Clax, by its discovery.
    let Some(instance) = clax_rt::sendable(crate::resolve::discover(&s, &origin)).await else {
        return Err(not_a_clax(&format!(
            "{origin} does not describe itself as a Clax instance (GET /.well-known/clax)"
        )));
    };
    let page = working_page(&s, &sid).await?;
    let st = s.clone();
    let asked_now = s
        .store_call(move |db| {
            let place = clax_http::surface::suggestion(&st, db, &sid, page.as_deref())?.r#where;
            let ctx = audit.for_session(db, &sid)?;
            db.ask_remote(
                &ctx,
                &Ask {
                    origin,
                    name: instance.name,
                    session: sid,
                    url,
                    reason,
                    artifact_id: place.artifact_id,
                    thread_id: place.thread_id,
                },
            )
        })
        .await?;
    let code = match &asked_now {
        Asked::Opened(r) | Asked::Joined(r) => code_for_ask(&s, r).await?,
        _ => None,
    };
    asked(asked_now, code)
}

/// The answer to an ask that the store answered `asked`, with the code of
/// an open request's sign-in.
fn asked(asked: Asked, code: Option<String>) -> Result<Response, ApiError> {
    let open = |r: &Request| {
        let mut v = json!({"status": "open", "request": for_agent(r)});
        if let Some(c) = &code {
            v["user_code"] = json!(c);
        }
        Json(v)
    };
    Ok(match asked {
        Asked::Opened(r) => (StatusCode::CREATED, open(&r)).into_response(),
        Asked::Joined(r) => open(&r).into_response(),
        Asked::Connected(remote) => {
            Json(json!({"status": "connected", "remote": remote})).into_response()
        }
        Asked::Muted => Json(json!({"status": "muted"})).into_response(),
        Asked::Backoff { until } => {
            Json(json!({"status": "not_now", "until": until})).into_response()
        }
        Asked::Capped => {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                format!(
                    "this session opened {} connection requests in the last day: wait for the person's answers",
                    clax_store::remote_requests::MAX_NEW_PER_SESSION
                ),
            ));
        }
    })
}

/// The code of open request `r`'s sign-in, for the asking agent to tell
/// the person: the live one, else one started at its origin now, which
/// sends the person back to the request's own page here once they decide
/// there. That sign-in waits unpolled for the request's Connect
/// ([`connect`]): nothing connects before the owner answers Connect, even
/// once it is approved there. `None` when the origin started none
/// (Connect then starts one).
async fn code_for_ask(s: &AppState, r: &Request) -> Result<Option<String>, ApiError> {
    let lock = s.remote_drivers.connect_lock(&r.origin);
    let _one = lock.lock().await;
    if let Some(code) = live_code(s, r).await? {
        return Ok(Some(code));
    }
    let back =
        clax_http::loopback::loopback_return(&format!("{}/inbox?connect={}", s.browser_base, r.id));
    let started = clax_rt::sendable(public::start_sign_in(
        &r.origin,
        &public::machine_name(),
        None,
        back.as_deref(),
        s.remote_deadline,
    ))
    .await;
    let (sign_in, return_to_kept) = match started {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(
                origin = r.origin.as_str(),
                code = e.code,
                "no sign-in started on an ask"
            );
            return Ok(None);
        }
    };
    let (code, until) = (sign_in.user_code.clone(), code_until(s));
    note_code(s, &r.id, &code, &until).await?;
    s.remote_drivers.keep_premade(
        &r.id,
        Premade {
            sign_in,
            return_to_kept,
            until,
        },
        &s.store.now(),
    );
    Ok(Some(code))
}

/// Until when a sign-in started now is shown and used, by this daemon's
/// clock: a hosted Clax's device sign-in lasts
/// [`DEVICE_TTL_SECS`](clax_store::device::DEVICE_TTL_SECS).
fn code_until(s: &AppState) -> String {
    clax_core::time::stamp(
        s.store.now_utc() + chrono::Duration::seconds(clax_store::device::DEVICE_TTL_SECS),
    )
}

/// The user code of open request `r`'s sign-in while it lives: its
/// Connect's, else its ask's.
async fn live_code(s: &AppState, r: &Request) -> Result<Option<String>, ApiError> {
    if let Some(p) = pending_of(s, r).await? {
        return Ok(p.user_code);
    }
    Ok(s.remote_drivers.premade_code(&r.id, &s.store.now()))
}

/// Records `code`, shown until `until`, as request `id`'s, for the owner's
/// views of it.
async fn note_code(s: &AppState, id: &str, code: &str, until: &str) -> Result<(), ApiError> {
    let (id, code, at) = (id.to_string(), code.to_string(), until.to_string());
    s.store_call(move |st| st.note_remote_request_code(&id, &code, &at))
        .await
}

/// The page session `sid` works on (its newest working record's, else
/// its artifact), which the request's place in Clax is weighed with.
async fn working_page(s: &AppState, sid: &str) -> Result<Option<String>, ApiError> {
    let raw = match s.working.newest_artifact_of(sid) {
        Some(aid) => Some(aid),
        None => {
            let id = sid.to_string();
            s.store_call(move |st| st.session_artifact(&id)).await?
        }
    };
    Ok(raw.filter(|a| clax_core::ArtifactId::parse(a).is_ok()))
}

/// What a waiting agent is told of request `r`, with the code of its
/// sign-in while it is open.
async fn answer_view(s: &AppState, r: &Request) -> Result<Value, ApiError> {
    let mut v = json!({
        "request_id": r.id,
        "status": r.status,
        "origin": r.origin,
        "name": r.name,
        "call_again": r.status == Status::Open,
    });
    if r.status == Status::Connected {
        v["remote"] = json!(r.remote_id);
    }
    if r.status == Status::Open
        && let Some(code) = live_code(s, r).await?
    {
        v["user_code"] = json!(code);
    }
    Ok(v)
}

/// `GET /api/remotes/requests/<id>?wait=<s>`, as the module comment says.
pub async fn poll(
    State(s): State<AppState>,
    d: DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
    q: Result<Query<super::questions::WaitQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    match d.caller(&s).await? {
        Caller::Owner { .. } | Caller::OwnerAgent { .. } => {}
        Caller::Anonymous => return Err(ApiError::unauthorized()),
        _ => return Err(ApiError::not_found()),
    }
    let id = path(p)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let started = Instant::now();
    let wait = Duration::from_secs(q.wait.min(MAX_WAIT_SECS));
    let Some((notify, _hold)) = s.questions.hold(&id, None) else {
        // As many polls as may wait on one request wait on it already:
        // this one answers how it stands now, and when to call again.
        let id1 = id.clone();
        let r = s.store_call(move |st| st.remote_request(&id1)).await?;
        let mut v = answer_view(&s, &r).await?;
        v["waited_s"] = json!(0);
        if r.status == Status::Open {
            v["retry_after_s"] = json!(RETRY_AFTER_S);
        }
        return Ok(Json(v));
    };
    let read = |end: super::questions::Ending| {
        let (id1, s) = (id.clone(), s.clone());
        async move {
            let r = s.store_call(move |st| st.remote_request(&id1)).await?;
            Ok((r.status != Status::Open || end.done).then_some(r))
        }
    };
    let r = super::questions::long_poll(&s, &id, notify, wait, read).await?;
    let mut v = answer_view(&s, &r).await?;
    v["waited_s"] = json!(started.elapsed().as_secs());
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerBody {
    /// `connect`, `not_now` or `never`.
    answer: String,
}

/// `POST /api/remotes/requests/<id>/answer`, as the module comment says.
pub async fn answer(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    by: Confirming,
    audit: DeferredAudit,
    headers: axum::http::HeaderMap,
    p: Result<Path<String>, PathRejection>,
    req: Result<Json<AnswerBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    local_only(&s)?;
    let caller = d.caller(&s).await?;
    clax_http::auth::require_owner_browser(&caller, "answering a connection request")?;
    let id = path(p)?;
    let b = body(req)?;
    // Once decided there, the person comes back to the request's own page here.
    let back = return_address(&s, &headers, &format!("/inbox?connect={id}"))?;
    decide(&s, &caller, &by, audit, id, &b.answer, back).await
}

/// The owner's answer `answer` to request `id`, its caller checked: the
/// one place every answer is decided. First, the answer goes through the
/// browser confirmation of the decisions that matter
/// ([`Decision::AnswerConnection`]). Recorded as `audit` resolves. A
/// Connect's sign-in sends the person back to `back` once they decide.
async fn decide(
    s: &AppState,
    caller: &Caller,
    by: &Confirming,
    audit: DeferredAudit,
    id: String,
    answer: &str,
    back: Option<String>,
) -> Result<Response, ApiError> {
    let decision = Decision::AnswerConnection {
        request_id: id.clone(),
        answer: answer.to_string(),
    };
    require_confirmation(s, caller, by, decision).await?;
    let id1 = id.clone();
    let (r, ctx) = s
        .store_call(move |st| Ok((st.remote_request(&id1)?, audit.resolve(st)?)))
        .await?;
    if r.status != Status::Open {
        return Err(closed(&r));
    }
    let out = match answer {
        "connect" => return connect(s, ctx, r, back).await,
        "not_now" => Answer::NotNow,
        "never" => Answer::Never,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_args",
                "answer is connect, not_now or never",
            ));
        }
    };
    let id1 = id.clone();
    let r = s
        .store_call(move |st| st.answer_remote_request(&ctx, &id1, out))
        .await?;
    s.remote_drivers.forget_premade(&id);
    s.questions.wake(&id);
    Ok(Json(json!({"request": json!(r)})).into_response())
}

/// 409 `request_closed` with the request's view.
fn closed(r: &Request) -> ApiError {
    let mut e = ApiError::new(
        StatusCode::CONFLICT,
        "request_closed",
        format!("this request is {} already", r.status),
    );
    e.extra.insert("request".into(), json!(r));
    e
}

/// Connect, recorded as `ctx`: the owner's add for the request's origin
/// (the sign-in its ask started while it lives, else a new one), the
/// daemon then polling its sign-in ([`drive`]). Connects take the origin's Connect
/// lock ([`clax_http::remote_drivers::RemoteDrivers::connect_lock`]), so
/// a second one, at once or later while the first's sign-in waits, answers that sign-in again (driving it when no task of this
/// daemon does, as after a restart) rather than starting another.
async fn connect(
    s: &AppState,
    ctx: AuditCtx,
    r: Request,
    back: Option<String>,
) -> Result<Response, ApiError> {
    let lock = s.remote_drivers.connect_lock(&r.origin);
    let _one = lock.lock().await;
    // Read again under the lock: another Connect may have started one.
    let id = r.id.clone();
    let r = s.store_call(move |st| st.remote_request(&id)).await?;
    if r.status != Status::Open {
        return Err(closed(&r));
    }
    if let Some(p) = pending_of(s, &r).await? {
        drive(s.clone(), r.id.clone(), p.clone());
        return Ok(Json(connect_view(&r, &p, false)).into_response());
    }
    let (remote, kept) = match s.remote_drivers.take_premade(&r.id, &s.store.now()) {
        Some(p) => {
            let name = public::default_name(&r.origin);
            let remote = keep_sign_in(s, r.origin.clone(), name, None, p.sign_in).await?;
            (remote, p.return_to_kept)
        }
        None => {
            let (remote, kept) =
                start_add(s, r.origin.clone(), None, None, None, back.as_deref()).await?;
            let code = remote.user_code.clone().unwrap_or_default();
            note_code(s, &r.id, &code, &code_until(s)).await?;
            (remote, kept)
        }
    };
    let (id, rid) = (r.id.clone(), remote.id.clone());
    let r = s
        .store_call(move |st| st.answer_remote_request(&ctx, &id, Answer::Connecting(rid)))
        .await?;
    // The store keeps a waiting sign-in another daemon recorded first.
    let started = remote.id.clone();
    let p = pending_of(s, &r).await?.unwrap_or(remote);
    let kept = kept && p.id == started;
    drive(s.clone(), r.id.clone(), p.clone());
    Ok(Json(connect_view(&r, &p, kept)).into_response())
}

/// The pending remote whose sign-in request `r`'s Connect started, while
/// it waits.
async fn pending_of(s: &AppState, r: &Request) -> Result<Option<Remote>, ApiError> {
    let Some(rid) = r.remote_id.clone() else {
        return Ok(None);
    };
    let found = s.store_call(move |st| st.find_remote(&rid)).await?;
    Ok(found.filter(|p| p.status == "pending" && Some(&p.id) == r.remote_id.as_ref()))
}

/// Drives again the sign-ins a Connect left waiting when this daemon last
/// stopped: each open request whose remote still waits for its sign-in.
/// A sign-in an ask started is not among them: no Connect took it, and it
/// was kept in memory alone. Nothing on a hosted daemon.
pub fn resume(s: &AppState) {
    if s.hosted.is_some() {
        return;
    }
    let s = s.clone();
    clax_rt::spawn(async move {
        let waiting = s
            .store_call(|st| {
                let mut out = Vec::new();
                for r in st.open_remote_requests()? {
                    let Some(rid) = r.remote_id.clone() else {
                        continue;
                    };
                    if let Some(p) = st.find_remote(&rid)?.filter(|p| p.status == "pending") {
                        out.push((r.id, p));
                    }
                }
                Ok(out)
            })
            .await;
        match waiting {
            Ok(w) => {
                for (id, p) in w {
                    drive(s.clone(), id, p);
                }
            }
            Err(e) => tracing::warn!(code = e.code, "cannot resume connection requests' sign-ins"),
        }
    });
}

fn connect_view(r: &Request, remote: &Remote, return_to_kept: bool) -> Value {
    let mut v = sign_in_view(remote, return_to_kept);
    v["request"] = json!(r);
    v
}

/// Polls pending remote `remote`'s sign-in, started by request `id`'s
/// Connect, every interval the remote asked for (on the question clock),
/// until it ends: connected answers the request `connected`; denied there
/// `dismissed`, holding new requests off as a "Not now"; expired, or the
/// remote forgotten by another poll, `dismissed`. Each end wakes the
/// waiting agents. It stops when the daemon does, or when the request is
/// no longer open.
///
/// At most one task of this daemon drives a request
/// ([`clax_http::remote_drivers::RemoteDrivers`]): a second call while one
/// runs does nothing.
fn drive(s: AppState, id: String, remote: Remote) {
    let Some(claim) = s.remote_drivers.claim(&id) else {
        return;
    };
    let every = Duration::from_secs(remote.poll_interval_s.unwrap_or(5).clamp(1, 60) as u64);
    clax_rt::spawn(async move {
        let _claim = claim;
        let mut shutdown = s.shutdown.clone();
        loop {
            let stop = async {
                if shutdown.wait_for(|v| *v).await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = s.question_sleeper.sleep(every) => {}
                () = stop => return,
            }
            match step(&s, &id, &remote.id).await {
                Ok(None) => continue,
                Ok(Some(ans)) => {
                    let id1 = id.clone();
                    let _ = s
                        .store_call(move |st| {
                            st.answer_remote_request(&AuditCtx::DAEMON, &id1, ans)
                        })
                        .await;
                    s.questions.wake(&id);
                    return;
                }
                Err(e) => {
                    tracing::warn!(request = id.as_str(), code = e.code, "sign-in poll failed");
                    if e.code == "request_settled" {
                        s.questions.wake(&id);
                        return;
                    }
                }
            }
        }
    });
}

/// One poll of request `id`'s sign-in on remote `rid`: the answer it ends
/// with, or `None` while it waits.
async fn step(s: &AppState, id: &str, rid: &str) -> Result<Option<Answer>, ApiError> {
    // One poll at a time, under the origin's Connect lock: a second driver
    // of the same sign-in (a stranded one beside its replacement) reads
    // what the first's poll left, rather than spending the used code again.
    let rid0 = rid.to_string();
    let origin = s
        .store_call(move |st| Ok(st.find_remote(&rid0)?.map(|r| r.origin)))
        .await?;
    let lock = origin.map(|o| s.remote_drivers.connect_lock(&o));
    let _one = match &lock {
        Some(l) => Some(l.lock().await),
        None => None,
    };
    let (id1, rid1) = (id.to_string(), rid.to_string());
    let (req, remote) = s
        .store_call(move |st| Ok((st.remote_request(&id1)?, st.find_remote(&rid1)?)))
        .await?;
    if req.status != Status::Open || req.remote_id.as_deref() != Some(rid) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "request_settled",
            "the request is no longer waiting on this sign-in",
        ));
    }
    let Some(remote) = remote else {
        return Ok(Some(Answer::Dismissed { hold_off: false }));
    };
    if remote.status == "connected" {
        return Ok(Some(Answer::Connected(remote.id)));
    }
    Ok(
        match clax_rt::sendable(public::poll_sign_in(s, &remote)).await {
            Ok(SignIn::Waiting) => None,
            Ok(SignIn::Connected(c)) => {
                owner_only(&s.home);
                Some(Answer::Connected(c.id))
            }
            Ok(SignIn::Refused("access_denied")) => Some(Answer::Dismissed { hold_off: true }),
            Ok(SignIn::Refused(_)) => Some(Answer::Dismissed { hold_off: false }),
            // Connected, or forgotten, by another poll between the read and
            // this one (two drivers of a stranded sign-in poll at once).
            Err(e) if e.code == "not_pending" => {
                let rid = remote.id.clone();
                match s.store_call(move |st| st.find_remote(&rid)).await? {
                    Some(r) if r.status == "connected" => Some(Answer::Connected(r.id)),
                    _ => Some(Answer::Dismissed { hold_off: false }),
                }
            }
            Err(e) => {
                // Past its expiry by this daemon's clock, a sign-in the remote
                // cannot be asked about is over.
                let now = s.store.now();
                if remote
                    .sign_in_expires_at
                    .as_deref()
                    .is_some_and(|t| !t.is_empty() && t <= now.as_str())
                {
                    let rid = remote.id.clone();
                    s.store_call(move |st| st.abandon_sign_in(&rid).map(|_| ()))
                        .await?;
                    Some(Answer::Dismissed { hold_off: false })
                } else {
                    return Err(e);
                }
            }
        },
    )
}

/// `GET /api/remotes/mutes`, as the module comment says.
pub async fn mutes(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    d.refuse_agents()?;
    who.require_owner("lists the muted Clax instances")?;
    let ms = s.store_call(|st| st.remote_mutes()).await?;
    Ok(Json(json!({
        "mutes": ms.iter().map(|(o, at)| json!({"origin": o, "muted_at": at})).collect::<Vec<_>>()
    })))
}

/// `DELETE /api/remotes/mutes/<origin>`, as the module comment says.
pub async fn unmute(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    clax_http::auth::require_owner_browser(&d.caller(&s).await?, "unmuting a Clax instance")?;
    let origin = path(p)?;
    let o = origin.clone();
    let unmuted = s.store_call(move |st| st.unmute_origin(&o)).await?;
    Ok(Json(json!({"origin": origin, "unmuted": unmuted})))
}
