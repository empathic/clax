//! A queue's consumers at work (`docs/contract.md`, "Report queue
//! consumers"): each call names its queue and consumer in its path,
//! `/api/queues/<qid>/consumers/<kid>/…`.
//!
//! - `GET …/next?wait=<s>` → `{report}`: the oldest report the consumer is
//!   offered, waiting up to `s` seconds (at most
//!   [`MAX_CONSUMER_WAIT_SECS`]) for one; `{report: null}` after the wait.
//! - `GET …/reports/<tid>` → `{report}`; `…/clip`, `…/comments/<cid>/clip`
//!   → the PNG; `…/diagnostics?capture=` → `{lines}`.
//! - `POST …/reports/<tid>/claim {session?}` → the lease and `told`, of a
//!   report offered to it now that no live lease holds (409
//!   `thread_taken` otherwise, its own included), telling `session` of it
//!   when that session may be told; `…/renew {fence?}` → the lease; `…/release {note?, retry?,
//!   fence?}` → `{report}`; `…/comments {body, fence?}` → 201 `{comment,
//!   report}`; `…/fix {summary, url?, commit?, release?, verify_url?,
//!   verify_after?, fence?}` → `{report}`; `…/resolve {reason?, fence?}` →
//!   `{report}`, which ends its lease. A write with `fence` is 409
//!   `lease_lost` under any other lease.
//!
//! A caller is the consumer through its token (`Authorization: Bearer
//! cxk_…`, matched in front of every other credential layer by
//! [`token_router`]), or a member of the queue through their own
//! credentials ([`ConsumerCall`]), who may run any of its consumers. Either
//! way the consumer reads the reports it is offered or has claimed (404
//! `not_found` for any other) and writes under its own lease, as an agent
//! does; what it writes is recorded as the consumer's, with the member
//! when there is one.
//!
//! `GET /api/queues/<qid>/consumers` → `{consumers}`: a member reads the
//! queue's consumers.

use super::artifacts::{body, path};
use super::queue_agent::{
    Announcer, CaptureQuery, announce_comment, announce_report, announce_resolved, last_comment,
    member_as, png,
};
use axum::Json;
use axum::Router;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequestParts, Path, Query, RawPathParams, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use clax_core::queue::{Consumer, MAX_CONSUMER_WAIT_SECS};
use clax_core::report::{NewFix, ResolveReason};
use clax_core::secret::Secret;
use clax_core::{CoreError, Event};
use clax_http::agent::{
    Agent, ConsumerClaim, ConsumerClip, ConsumerCommentClip, ConsumerDiagnostics, ConsumerFix,
    ConsumerNext, ConsumerRelease, ConsumerRenew, ConsumerReply, ConsumerReportGet,
    ConsumerResolve, ConsumersList, Need,
};
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::queues::{ReportWriter, Visibility, member_key};
use serde::Deserialize;
use serde_json::{Value, json};
use std::marker::PhantomData;
use std::time::Duration;

/// The consumer a call acts as, and the member whose credentials it came
/// with (their member key; `None` through the consumer's token).
pub struct ConsumerCall<N: Need> {
    pub consumer: Consumer,
    person: Option<String>,
    _n: PhantomData<N>,
}

impl<N: Need> ConsumerCall<N> {
    /// The audit context of this call's writes ([`DeferredAudit::consumer`]).
    fn ctx(&self, audit: DeferredAudit) -> clax_core::audit::AuditCtx {
        audit.consumer(
            &self.consumer.queue_id,
            &self.consumer.id,
            self.person.clone(),
        )
    }
}

fn invalid_token() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "that token is not this consumer's",
    )
}

/// The person `c` acts as on a queue (`Some(None)`: the owner).
fn person_of(c: &Caller) -> Option<Option<String>> {
    match c {
        Caller::Owner { .. } | Caller::OwnerAgent { .. } => Some(None),
        Caller::PersonAgent { person, .. } => Some(person.clone()),
        Caller::Person { viewer } => Some(Some(viewer.public_id.clone())),
        Caller::Viewer { .. } | Caller::Anonymous => None,
    }
}

impl<N: Need> FromRequestParts<AppState> for ConsumerCall<N> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, s: &AppState) -> Result<Self, ApiError> {
        let params = RawPathParams::from_request_parts(parts, s)
            .await
            .map_err(|_| ApiError::not_found())?;
        let param = |name: &str| {
            params
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
                .unwrap_or_default()
        };
        let (qid, kid) = (param("qid"), param("kid"));
        if clax_http::reporter::carries_consumer_token(&parts.headers) {
            let Some(token) = clax_http::reporter::consumer_token(&parts.headers) else {
                return Err(invalid_token());
            };
            if parts.headers.contains_key(header::ORIGIN)
                || parts.headers.contains_key(header::COOKIE)
            {
                return Err(ApiError::forbidden(
                    "forbidden_origin",
                    "a consumer's token is sent server to server, without an Origin or cookie",
                ));
            }
            let sha = Secret::new(token.to_string()).sha256_hex();
            let k = s
                .store_call(move |st| st.consumer_by_token(&sha))
                .await?
                .ok_or_else(invalid_token)?;
            if k.queue_id != qid || k.id != kid {
                return Err(invalid_token());
            }
            return Ok(ConsumerCall {
                consumer: k,
                person: None,
                _n: PhantomData,
            });
        }
        let a = Agent::<N>::from_request_parts(parts, s).await?;
        member_as(s, &a.caller, &qid).await?;
        let person = person_of(&a.caller).ok_or_else(|| ApiError::from(CoreError::NotAMember))?;
        let k = s
            .store_call(move |st| st.consumer(&qid, &kid))
            .await?
            .ok_or_else(ApiError::not_found)?;
        Ok(ConsumerCall {
            consumer: k,
            person: Some(member_key(person.as_deref()).to_string()),
            _n: PhantomData,
        })
    }
}

/// The consumer calls for a request carrying a consumer's token, mounted
/// in front of every other credential layer; any other route answers that
/// token 401 `invalid_token`.
pub fn token_router(state: AppState) -> Router {
    Router::new()
        .route("/api/queues/{qid}/consumers/{kid}/next", get(next))
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}",
            get(get_one),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/clip",
            get(clip),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/comments/{cid}/clip",
            get(comment_clip),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/diagnostics",
            get(diagnostics),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/claim",
            post(claim),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/renew",
            post(renew),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/release",
            post(release),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/comments",
            post(reply),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/fix",
            post(fix),
        )
        .route(
            "/api/queues/{qid}/consumers/{kid}/reports/{tid}/resolve",
            post(resolve),
        )
        .fallback(|| async { clax_http::reporter::consumer_refused_elsewhere().into_response() })
        .with_state(state)
}

/// `GET /api/queues/<qid>/consumers` → `{consumers}`: the queue's
/// consumers, oldest first, each `{id, queue_id, name, mode, created_at}`;
/// for any member.
pub async fn list(
    State(s): State<AppState>,
    a: Agent<ConsumersList>,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let qid = path(p)?;
    member_as(&s, &a.caller, &qid).await?;
    let consumers = s.store_call(move |st| st.consumers(&qid)).await?;
    Ok(Json(json!({ "consumers": consumers })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct NextQuery {
    #[serde(default)]
    wait: u64,
}

/// `GET …/next?wait=<s>` → `{report}`: the oldest report the consumer is
/// offered, or after `s` seconds without one, `{report: null}`. Each read
/// takes the consumer as it is then: one deleted meanwhile is refused as
/// it would be at the call's start.
pub async fn next(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerNext>,
    q: Result<Query<NextQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let wait = Duration::from_secs(q.wait.min(MAX_CONSUMER_WAIT_SECS));
    let token = k.person.is_none();
    let k = k.consumer;
    // Subscribed before the read: a change between the two is heard.
    let mut heard = s.events.subscribe();
    let read = |k: Consumer| {
        let s = s.clone();
        async move {
            match s
                .store_call(move |st| st.next_for_consumer(&k.queue_id, &k.id))
                .await
            {
                Err(e) if e.code == "not_found" && token => Err(invalid_token()),
                r => r,
            }
        }
    };
    let deadline = clax_rt::time::Instant::now() + wait;
    let mut open = true;
    loop {
        let changed = s.consumers_changed.notified();
        tokio::pin!(changed);
        let found = read(k.clone()).await?;
        if found.is_some() || !open || clax_rt::time::Instant::now() >= deadline {
            return Ok(Json(json!({ "report": found })));
        }
        let report = async {
            loop {
                match heard.recv().await {
                    Ok(e) => {
                        if matches!(&e.event, Event::Report { queue_id, .. } if *queue_id == k.queue_id)
                        {
                            break true;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break false,
                }
            }
        };
        tokio::select! {
            more = report => open = more,
            () = &mut changed => {}
            () = clax_rt::time::sleep_until(deadline) => {}
        }
    }
}

/// `GET …/reports/<tid>` → `{report}`.
pub async fn get_one(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerReportGet>,
    p: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (_, _, tid) = path(p)?;
    let k = k.consumer;
    let report = s.store_call(move |st| st.consumer_report(&k, &tid)).await?;
    Ok(Json(json!({ "report": report })))
}

/// `GET …/reports/<tid>/clip`: the report's clip PNG; 404 when it has none.
pub async fn clip(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerClip>,
    p: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let (_, _, tid) = path(p)?;
    let k = k.consumer;
    let bytes = s
        .store_call_async(move |st| async move {
            st.consumer_report(&k, &tid)?;
            st.report_clip_async(&k.queue_id, &tid, Visibility::All)
                .await?
                .ok_or(CoreError::NotFound)
        })
        .await?;
    Ok(png(bytes, CONSUMER_CLIP_CACHE))
}

/// `GET …/reports/<tid>/comments/<cid>/clip`: a reopen comment's PNG; 404
/// when it carries none.
pub async fn comment_clip(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerCommentClip>,
    p: Result<Path<(String, String, String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let (_, _, tid, cid) = path(p)?;
    let k = k.consumer;
    let bytes = s
        .store_call_async(move |st| async move {
            st.consumer_report(&k, &tid)?;
            st.report_comment_clip_async(&k.queue_id, &tid, &cid, Visibility::All)
                .await?
                .ok_or(CoreError::NotFound)
        })
        .await?;
    Ok(png(bytes, CONSUMER_CLIP_CACHE))
}

/// How long a consumer keeps a clip.
const CONSUMER_CLIP_CACHE: &str = "private, max-age=3600";

/// `GET …/reports/<tid>/diagnostics?capture=` → `{lines}`, as the triage
/// route answers.
pub async fn diagnostics(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerDiagnostics>,
    p: Result<Path<(String, String, String)>, PathRejection>,
    q: Result<Query<CaptureQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (_, _, tid) = path(p)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let k = k.consumer;
    let lines = s
        .store_call(move |st| {
            st.consumer_report(&k, &tid)?;
            st.report_diagnostics(&k.queue_id, &tid, Visibility::All, q.capture)
        })
        .await?;
    Ok(Json(json!({ "lines": lines.unwrap_or_default() })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ClaimBody {
    #[serde(default)]
    session: Option<String>,
}

/// `POST …/reports/<tid>/claim {session?}` → the lease and `told`: the
/// consumer claims a report offered to it now that no live lease holds,
/// its own included. With `session`, the agent session the claim is made
/// for is told of it (a `claimed` wake, `told: true`) while it is live and
/// acts for a member of the queue; any other session is not told, and the
/// claim stands.
pub async fn claim(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerClaim>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
    raw: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let (qid, _, tid) = path(p)?;
    let b: ClaimBody = optional_body(&raw)?;
    let ctx = k.ctx(audit);
    let k = k.consumer;
    let t = tid.clone();
    let (lease, woken) = s
        .store_call(move |st| st.claim_as_consumer_for(&ctx, &k, &t, b.session.as_deref()))
        .await?;
    announce_report(&s, &qid, &tid).await;
    let told = !woken.targets.is_empty();
    super::queue_reporter::wake_watchers(&s, woken).await;
    let mut v = json!(lease);
    v["told"] = json!(told);
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RenewBody {
    #[serde(default)]
    fence: Option<u64>,
}

/// A body that may be empty: `T`'s default then.
fn optional_body<T: serde::de::DeserializeOwned + Default>(
    raw: &axum::body::Bytes,
) -> Result<T, ApiError> {
    if raw.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(raw).map_err(|e| ApiError::bad_request("invalid_args", e.to_string()))
}

/// `POST …/reports/<tid>/renew {fence?}` → the lease, extended; a
/// heartbeat. With `fence`, 409 `lease_lost` under another lease.
pub async fn renew(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerRenew>,
    _o: SameOrigin,
    p: Result<Path<(String, String, String)>, PathRejection>,
    raw: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let (qid, _, tid) = path(p)?;
    let b: RenewBody = optional_body(&raw)?;
    let k = k.consumer;
    let t = tid.clone();
    let lease = s
        .store_call(move |st| st.renew_as_consumer(&k, &t, b.fence))
        .await?;
    announce_report(&s, &qid, &tid).await;
    Ok(Json(json!(lease)))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ReleaseBody {
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    retry: bool,
    #[serde(default)]
    fence: Option<u64>,
}

/// `POST …/reports/<tid>/release {note?, retry?}` → `{report}`: the
/// consumer lets its claim go. The report is not offered to it again until
/// its next news, unless `retry`. Its `note` is posted for the queue's
/// members alone.
pub async fn release(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerRelease>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
    raw: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let (_, _, tid) = path(p)?;
    let b: ReleaseBody = optional_body(&raw)?;
    let ctx = k.ctx(audit);
    let k = k.consumer;
    let t = tid.clone();
    let an = Announcer::of(&s);
    let report = s
        .store_call(move |st| {
            let report = st.release_as_consumer(&ctx, &k, &t, b.note, b.retry, b.fence)?;
            if let Err(e) = announce_comment(&an, st, &t, last_comment(&report).as_deref()) {
                tracing::warn!(error = ?e, "announcing a consumer's release failed");
            }
            Ok(report)
        })
        .await?;
    Ok(Json(json!({ "report": report })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyBody {
    body: String,
    #[serde(default)]
    fence: Option<u64>,
}

/// `POST …/reports/<tid>/comments {body}` → 201 `{comment, report}`: the
/// consumer's reply, under its live lease.
pub async fn reply(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerReply>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
    req: Result<Json<ReplyBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let (qid, _, tid) = path(p)?;
    let b = body(req)?;
    let ctx = k.ctx(audit);
    let k = k.consumer;
    let an = Announcer::of(&s);
    let out = s
        .store_call(move |st| {
            let (c, report) = st.report_reply(
                &ctx,
                &qid,
                &tid,
                &ReportWriter::Consumer(&k, b.fence),
                &b.body,
            )?;
            if let Err(e) = announce_comment(&an, st, &tid, Some(&c.id)) {
                tracing::warn!(error = ?e, "announcing a consumer's reply failed");
            }
            Ok(json!({"comment": c, "report": report}))
        })
        .await?;
    Ok((StatusCode::CREATED, Json(out)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixBody {
    summary: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    release: Option<String>,
    #[serde(default)]
    verify_url: Option<String>,
    #[serde(default)]
    verify_after: Option<String>,
    #[serde(default)]
    fence: Option<u64>,
}

/// `POST …/reports/<tid>/fix {summary, url?, commit?, release?,
/// verify_url?, verify_after?}` → `{report}`, `fix_proposed`: the
/// consumer's fix, under its live lease, which ends with it.
pub async fn fix(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerFix>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
    req: Result<Json<FixBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (qid, _, tid) = path(p)?;
    let b = body(req)?;
    let ctx = k.ctx(audit);
    let k = k.consumer;
    let an = Announcer::of(&s);
    let report = s
        .store_call(move |st| {
            let fix = NewFix {
                summary: b.summary,
                url: b.url,
                commit: b.commit,
                release: b.release,
                verify_url: b.verify_url,
                verify_after: b.verify_after,
            };
            let report =
                st.propose_fix(&ctx, &qid, &tid, &ReportWriter::Consumer(&k, b.fence), fix)?;
            if let Err(e) = announce_comment(&an, st, &tid, last_comment(&report).as_deref()) {
                tracing::warn!(error = ?e, "announcing a consumer's fix failed");
            }
            Ok(report)
        })
        .await?;
    Ok(Json(json!({ "report": report })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ResolveBody {
    #[serde(default)]
    reason: Option<ResolveReason>,
    #[serde(default)]
    fence: Option<u64>,
}

/// `POST …/reports/<tid>/resolve {reason?}` → `{report}`: the consumer's
/// resolve, under its live lease, for `reason` (default `other`).
pub async fn resolve(
    State(s): State<AppState>,
    k: ConsumerCall<ConsumerResolve>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
    raw: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let (qid, _, tid) = path(p)?;
    let b: ResolveBody = optional_body(&raw)?;
    let reason = b.reason.unwrap_or(ResolveReason::Other);
    let ctx = k.ctx(audit);
    let k = k.consumer;
    let an = Announcer::of(&s);
    let report = s
        .store_call(move |st| {
            let (t, touched, report) = st.resolve_report(
                &ctx,
                &qid,
                &tid,
                &ReportWriter::Consumer(&k, b.fence),
                reason,
            )?;
            announce_resolved(&an, st, &ctx, &t, None, &touched);
            Ok(report)
        })
        .await?;
    Ok(Json(json!({ "report": report })))
}
