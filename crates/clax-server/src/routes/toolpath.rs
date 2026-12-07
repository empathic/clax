//! The audit history's routes (spec 2026-10-06-toolpath-audit-design
//! §8.3): `GET /api/toolpath/export`, which streams the selected history as
//! a Toolpath document, and `GET /api/toolpath/status`, the journal's
//! state, both the owner's alone; and the agent side's tool-call records
//! (§6.7), `POST /api/sessions/<sid>/tool-calls` and `POST /api/tool-calls`.

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use clax_core::audit::ToolCallReport;
use clax_http::agent::TokenOrAgent;
use clax_http::audit::DeferredAudit;
use clax_http::auth::RequireToken;
use clax_http::error::ApiError;
#[cfg(not(target_arch = "wasm32"))]
use clax_http::exports::Exports;
use clax_http::identity::Identity;
use clax_http::state::AppState;
#[cfg(not(target_arch = "wasm32"))]
use clax_rt::wall::Instant;
#[cfg(not(target_arch = "wasm32"))]
use clax_store::toolpath::RenderEnv;
use clax_store::toolpath::project;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

/// Whether `who` may read the audit history: the owner, by the daemon
/// token or the owner cookie (spec §8.3). Checked from the credentials
/// alone, before anything is read or made.
fn owner_reads_history(who: &Identity) -> Result<(), clax_http::error::ApiError> {
    if who.token || who.owner_cookie {
        Ok(())
    } else {
        Err(clax_http::error::ApiError::forbidden(
            "forbidden",
            "only the owner (the token or the owner cookie) reads the audit history",
        ))
    }
}

/// Whether `who` reads the audit history as the owner does
/// ([`owner_reads_history`]).
pub fn reads_history(who: &Identity) -> bool {
    owner_reads_history(who).is_ok()
}

/// That `who` may export the audit history: the owner
/// ([`owner_reads_history`], answering `true`), or an admin's browser
/// (`false`). Anyone else gets [`owner_reads_history`]'s refusal.
///
/// # Errors
/// As above; the store's.
pub async fn admin_reads_history(
    s: &AppState,
    d: &clax_http::agent::DeniedToGrants,
    who: &Identity,
) -> Result<bool, clax_http::error::ApiError> {
    let Err(refused) = owner_reads_history(who) else {
        return Ok(true);
    };
    let caller = d.caller(s).await?;
    if !matches!(caller, clax_http::auth::Caller::Person { .. }) {
        return Err(refused);
    }
    let admin = s
        .store_call(move |st| clax_http::bot::role_of(st, &caller))
        .await?
        .is_admin();
    if admin { Ok(false) } else { Err(refused) }
}

/// The export a `GET /api/toolpath/export` query asks for: the CLI's options
/// as parameters (`artifact`, `live` and `by_session` repeat; `since`,
/// `until`, `shape`, `format` and the flags `no_text`, `no_names`,
/// `no_paths` and `pretty`, `true` or `false`, appear at most once). An
/// unknown or repeated parameter is refused, so a misspelt option never
/// widens an export.
pub fn export_query(query: &str) -> Result<project::Export, clax_http::error::ApiError> {
    use clax_http::error::ApiError;
    let mut req = project::Export::default();
    let mut seen: Vec<String> = Vec::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        let (k, v) = (k.into_owned(), v.into_owned());
        let once = !matches!(k.as_str(), "artifact" | "live" | "by_session");
        if once && seen.contains(&k) {
            return Err(ApiError::bad_request(
                "invalid_parameter",
                format!("{k} may be given once"),
            ));
        }
        seen.push(k.clone());
        let flag = |v: &str| match v {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(ApiError::bad_request(
                "invalid_parameter",
                format!("{k} is true or false, not '{v}'"),
            )),
        };
        match k.as_str() {
            "artifact" => req.selection.artifacts.push(v),
            "live" => req.selection.live_pages.push(v),
            "by_session" => req.selection.by_sessions.push(v),
            "since" => req.selection.since = Some(v),
            "until" => req.selection.until = Some(v),
            "shape" => {
                req.shape = project::Shape::parse(&v).ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_parameter",
                        format!("shape is artifacts or journal, not '{v}'"),
                    )
                })?
            }
            "format" => {
                req.format = project::Format::parse(&v).ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_parameter",
                        format!("format is json or jsonl, not '{v}'"),
                    )
                })?
            }
            "no_text" => req.redaction.no_text = flag(&v)?,
            "no_names" => req.redaction.no_names = flag(&v)?,
            "no_paths" => req.redaction.no_paths = flag(&v)?,
            "pretty" => req.pretty = flag(&v)?,
            _ => {
                return Err(ApiError::bad_request(
                    "unknown_parameter",
                    format!(
                        "unknown parameter {k}; the parameters are artifact, live, by_session, since, until, shape, format, no_text, no_names, no_paths and pretty"
                    ),
                ));
            }
        }
    }
    Ok(req)
}

/// The size of the chunks an export streams.
#[cfg(not(target_arch = "wasm32"))]
const EXPORT_CHUNK: usize = 64 * 1024;

/// How many chunks wait between an export job and its response body.
#[cfg(not(target_arch = "wasm32"))]
const EXPORT_QUEUE: usize = 4;

#[cfg(not(target_arch = "wasm32"))]
type Chunk = Result<axum::body::Bytes, std::io::Error>;

/// The writer an export job writes through: chunks of [`EXPORT_CHUNK`]
/// bytes, handed to the response body over a bounded channel, each waiting
/// at most the stall limit for room, until the export's deadline. Native
/// only: it blocks its thread on the response body's room, and a Worker's
/// store job runs on the only thread.
#[cfg(not(target_arch = "wasm32"))]
pub struct ChunkWriter {
    tx: tokio::sync::mpsc::Sender<Chunk>,
    rt: clax_rt::Handle,
    buf: Vec<u8>,
    stall: Duration,
    deadline: Instant,
}

#[cfg(not(target_arch = "wasm32"))]
impl ChunkWriter {
    fn ship(&mut self) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        if self.buf.is_empty() {
            return Ok(());
        }
        if Instant::now() > self.deadline {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "the export ran past its time limit",
            ));
        }
        let chunk = axum::body::Bytes::from(std::mem::replace(
            &mut self.buf,
            Vec::with_capacity(EXPORT_CHUNK),
        ));
        let (tx, stall) = (self.tx.clone(), self.stall);
        match self
            .rt
            .block_on(async move { clax_rt::time::timeout(stall, tx.send(Ok(chunk))).await })
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(Error::new(
                ErrorKind::BrokenPipe,
                "the export's reader went away",
            )),
            Err(_) => Err(Error::new(
                ErrorKind::TimedOut,
                "the export's reader stopped reading",
            )),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::io::Write for ChunkWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= EXPORT_CHUNK {
            self.ship()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.ship()
    }
}

/// The response of an export job that `start` runs, writing through the
/// [`ChunkWriter`] it is given (on a thread that may block).
///
/// Nothing the job writes is sent until a whole chunk or the job's end, so
/// a job that fails before its first chunk is an error status. After that,
/// the job's outcome decides how the body ends: once every chunk is sent,
/// the body awaits the job, and anything but success (an error, a reader
/// that stalled, the time limit, a panic) ends it with an error, which
/// aborts the transfer. A truncated export never ends like a whole one.
#[cfg(not(target_arch = "wasm32"))]
pub async fn stream_export<F>(
    content_type: &'static str,
    limits: &Exports,
    start: F,
) -> Result<axum::response::Response, clax_http::error::ApiError>
where
    F: FnOnce(ChunkWriter) -> clax_rt::JoinHandle<clax_core::Result<()>>,
{
    use axum::response::IntoResponse;
    use futures::StreamExt;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Chunk>(EXPORT_QUEUE);
    let w = ChunkWriter {
        tx,
        rt: clax_rt::Handle::current(),
        buf: Vec::with_capacity(EXPORT_CHUNK),
        stall: limits.stall,
        deadline: Instant::now() + limits.ceiling,
    };
    let job = start(w);
    let Some(first) = rx.recv().await else {
        return match job.await {
            Ok(Ok(())) => Err(clax_http::error::ApiError::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the export wrote nothing",
            )),
            Ok(Err(e)) => Err(e.into()),
            Err(e) => {
                tracing::error!(error = %e, "the export task failed");
                Err(clax_core::CoreError::TaskFailed.into())
            }
        };
    };
    let end = futures::stream::once(async move {
        let failed = match job.await {
            Ok(Ok(())) => return None,
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        tracing::warn!(error = %failed, "an export stopped partway");
        Some(Err(std::io::Error::other("the export stopped partway")))
    })
    .filter_map(std::future::ready);
    let body = futures::stream::once(async move { first })
        .chain(tokio_stream::wrappers::ReceiverStream::new(rx))
        .chain(end);
    let mut res = axum::body::Body::from_stream(body).into_response();
    let h = res.headers_mut();
    h.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    h.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(res)
}

/// `GET /api/toolpath/export` (spec §8.3): the selected history as a
/// Toolpath document, streamed. Owner only: anyone else gets 403 before
/// anything is read. One export runs at a time; another gets 503
/// `export_busy` before any work. The export reads one snapshot, in one
/// read transaction on a store worker, and writes as it reads, so memory
/// holds a few chunks and one path's actors, never the document. A refusal
/// is an error status, since it comes before the first byte; a failure
/// after it aborts the transfer ([`stream_export`]). The history holds
/// every person's content unfiltered, so the owner's agents get 403
/// `not_for_agents` (spec 2026-10-08-multi-agent-multi-person §7.5).
/// Admins export too (spec 2026-10-21-claxbot-design §9.2, who read every
/// audit event): a connected person's browser whose person the owner made
/// an admin, refused live pages (`live`, or an `artifact` that is one),
/// which are the owner's alone. On a hosted daemon it leaves out every
/// step that names an artifact out of the exporter's reach (the owner's,
/// or an admin's own: spec 2026-10-22 §3), and an `artifact` selector
/// naming one is 400 `unknown_artifact`; steps that name no artifact stay.
/// There a `view.audit` anyone but the exporter recorded is exported
/// without its search words (`q` in its `filters`), whatever `no_text`.
#[cfg(not(target_arch = "wasm32"))]
pub async fn export(
    axum::extract::State(s): axum::extract::State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    who: Identity,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> Result<axum::response::Response, clax_http::error::ApiError> {
    let owner = admin_reads_history(&s, &d, &who).await?;
    d.refuse_agents()?;
    // An admin who is not the owner exports their own reach on hosted.
    let admin = match (owner, s.hosted.is_some()) {
        (false, true) => match d.caller(&s).await? {
            clax_http::auth::Caller::Person { viewer } => Some(viewer.public_id),
            _ => return Err(ApiError::not_found()),
        },
        _ => None,
    };
    let req = export_query(query.as_deref().unwrap_or(""))?;
    if !owner
        && (!req.selection.live_pages.is_empty()
            || req
                .selection
                .artifacts
                .iter()
                .any(|a| s.live_ids.contains(a)))
    {
        return Err(clax_http::error::ApiError::forbidden(
            "forbidden",
            "live pages' history is the owner's alone",
        ));
    }
    let content_type = match req.format {
        project::Format::Json => "application/json",
        project::Format::Jsonl => "application/x-ndjson",
    };
    let permit = s.exports.permits().try_acquire_owned().map_err(|_| {
        clax_http::error::ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "export_busy",
            "another export is running; try again when it ends",
        )
    })?;
    let (view_base, version) = (s.browser_base.clone(), s.version);
    let store = s.store.clone();
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.clone());
    stream_export(content_type, &s.exports, move |mut w| {
        clax_rt::spawn(async move {
            store
                .call(move |st| {
                    let _permit = permit;
                    let mut req = req;
                    if hosted {
                        req.selection.out_of_reach = match &admin {
                            None => out_of_owners_reach(st)?,
                            Some(person) => out_of_persons_reach(st, person, &live)?,
                        };
                        // Others' search words are their own.
                        req.selection.words_of = Some(
                            admin
                                .clone()
                                .unwrap_or_else(|| clax_store::roles::OWNER.to_string()),
                        );
                    }
                    let env = project::ExportEnv {
                        render: RenderEnv::export(st.install_id()?, view_base),
                        clax_version: version.to_string(),
                        clax_commit: clax_core::build_commit().to_string(),
                    };
                    st.export(&req, &env, &mut w)
                })
                .await
        })
    })
    .await
}

/// The artifacts out of the owner's reach on a hosted daemon, as the
/// owner's listings decide it ([`clax_http::hosted::MemberRights::lists`]):
/// what the owner's export leaves out.
#[cfg(not(target_arch = "wasm32"))]
fn out_of_owners_reach(
    st: &clax_store::Store,
) -> clax_core::Result<std::collections::BTreeSet<String>> {
    let owner = clax_http::hosted::MemberRights::owner(st)?;
    Ok(st
        .artifacts_made_by_people()?
        .into_iter()
        .filter(|a| !owner.lists(st, a))
        .collect())
}

/// The artifacts out of person `person`'s reach on a hosted daemon (a
/// public ID), as their listings decide it
/// ([`clax_http::hosted::MemberRights::lists`]): of every artifact the
/// store or the history names, each their scope does not list, a purged
/// one included, and every live page (`live`), the owner's alone. What
/// an admin's export leaves out.
#[cfg(not(target_arch = "wasm32"))]
fn out_of_persons_reach(
    st: &clax_store::Store,
    person: &str,
    live: &clax_realtime::live::LiveIds,
) -> clax_core::Result<std::collections::BTreeSet<String>> {
    let scope = clax_http::hosted::MemberRights::of_person(st, person)?;
    Ok(st
        .artifact_ids_known()?
        .into_iter()
        .filter(|a| live.contains(a) || !scope.lists(st, a))
        .collect())
}

/// `GET /api/toolpath/status` (spec §3.5, §8.3): the journal's state.
/// Owner only. `journal` says whether the appender runs; `segment` is the
/// open segment's file name (else the newest one's), `cursor` the last
/// journalled `seq` against `newest_seq`, the newest recorded; `lag_ms` is
/// how long the journal has trailed the table (0 when caught up), and
/// `last_error` why it is behind or off, and `warning` a problem that does
/// not hold it back (retention). Each is null when there is none,
/// and `cursor` and `lag_ms` are null while the journal does not run.
pub async fn status(
    axum::extract::State(s): axum::extract::State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    who: Identity,
) -> Result<axum::Json<serde_json::Value>, clax_http::error::ApiError> {
    owner_reads_history(&who)?;
    let newest = s.store_call(|st| st.newest_seq()).await?;
    let j = s.journal.get();
    let lag = s.journal.lag_ms(newest, chrono::Utc::now());
    Ok(axum::Json(serde_json::json!({
        "journal": j.journal,
        "dir": clax_http::audit::journal_dir(&s.home),
        "segment": j.segment,
        "cursor": j.cursor.filter(|_| j.journal),
        "newest_seq": newest,
        "lag_ms": lag,
        "last_error": j.last_error,
        "warning": j.warning,
    })))
}

/// The report of a tool-calls request, checked: 400 `invalid_json` when
/// it does not decode, `invalid_tool_call` when it fails
/// [`ToolCallReport::validate`].
fn tool_call_report(
    req: Result<axum::Json<ToolCallReport>, JsonRejection>,
) -> Result<ToolCallReport, ApiError> {
    let report = crate::routes::artifacts::body(req)?;
    report
        .validate()
        .map_err(|why| ApiError::bad_request("invalid_tool_call", why))?;
    Ok(report)
}

/// The response of a tool-calls request: 201 `{recorded, seq}` when it
/// recorded the call, 200 `{recorded: false}` when the call was already
/// recorded.
fn tool_call_response(seq: Option<i64>) -> (StatusCode, axum::Json<serde_json::Value>) {
    match seq {
        Some(seq) => (
            StatusCode::CREATED,
            axum::Json(serde_json::json!({"recorded": true, "seq": seq})),
        ),
        None => (
            StatusCode::OK,
            axum::Json(serde_json::json!({"recorded": false})),
        ),
    }
}

/// `POST /api/sessions/<sid>/tool-calls` (token, or an agent of another
/// machine for its own session): records `tool.call` for a call session
/// `sid`'s agent side made, once the result has gone back (spec §6.7), as
/// that session's agent, listing in `produced` the events recorded under
/// the call for that session. A call already recorded records nothing; a
/// session that never existed is 404 `unknown_session`, and nothing is
/// recorded (an ended session's late reports are kept). A person's agent
/// naming an artifact it may not read reports a call about none.
pub async fn session_tool_call(
    State(s): State<AppState>,
    TokenOrAgent(a): TokenOrAgent<clax_http::agent::ToolCallReport>,
    audit: DeferredAudit,
    p: Result<Path<String>, PathRejection>,
    req: Result<axum::Json<ToolCallReport>, JsonRejection>,
) -> Result<(StatusCode, axum::Json<serde_json::Value>), ApiError> {
    let sid = crate::routes::artifacts::path(p)?;
    if !clax_core::ids::is_ulid(&sid) {
        return Err(ApiError::bad_request(
            "invalid_session",
            "the session ID is not a ULID",
        ));
    }
    let mut report = tool_call_report(req)?;
    if a.grant().is_some()
        && let Some(raw) = report.artifact_id.take()
    {
        report.artifact_id = a
            .named_artifact(&s, &raw)
            .await
            .ok()
            .map(|id| id.as_str().to_string());
    }
    let id = sid.clone();
    let recorded = s
        .store_call(move |st| {
            if st.session_actor(&id)?.is_none() {
                return Ok(None);
            }
            let ctx = audit.for_session(st, &id)?;
            st.record_tool_call(&ctx, &report).map(Some)
        })
        .await?;
    let Some(seq) = recorded else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_session",
            "no such session",
        ));
    };
    if seq.is_some() {
        // A call-ID report of this session may be waiting for this call.
        s.call_ids.recorded(&sid);
    }
    Ok(tool_call_response(seq))
}

/// `POST /api/tool-calls` (token): the same for an agent side with no
/// session, the daemon's own `/mcp` (`x-clax-via: mcp`), recorded as the
/// sessionless agent.
pub async fn tool_call(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    audit: DeferredAudit,
    req: Result<axum::Json<ToolCallReport>, JsonRejection>,
) -> Result<(StatusCode, axum::Json<serde_json::Value>), ApiError> {
    let report = tool_call_report(req)?;
    let seq = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            st.record_tool_call(&ctx, &report)
        })
        .await?;
    Ok(tool_call_response(seq))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadSnippetQuery {
    /// Optional comment ID anchoring the turn window.
    #[serde(default)]
    comment_id: Option<String>,
    /// Maximum steps returned (`1..=50`, default `20`).
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/artifacts/<aid>/threads/<tid>/toolpath[?comment_id=<cid>&limit=<n>]`:
/// returns a bounded, viewer-safe Toolpath turn snippet for thread `tid`
/// (`Cache-Control: private, no-store`).
///
/// Refuses with 404 when `external_info` is hidden for the artifact, when the
/// artifact is a hidden draft, when the thread does not belong to `aid`, or
/// when `comment_id` names a missing or withheld comment. Refuses with 400
/// `invalid_args` when `limit` is outside `1..=50` or `comment_id` is not a
/// ULID.
pub async fn thread_snippet(
    State(s): State<AppState>,
    a: clax_http::agent::Agent<clax_http::agent::ThreadToolpath>,
    p: Result<Path<(String, String)>, PathRejection>,
    q: Result<axum::extract::Query<ThreadSnippetQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse as _;
    use clax_store::toolpath::snippet::{DEFAULT_SNIPPET_LIMIT, MAX_SNIPPET_LIMIT};

    let (aid, tid) = super::artifacts::path(p)?;
    let id = clax_http::headers::parse_id(&aid)?;
    if s.store.is_hidden(id.as_str()) {
        return Err(ApiError::not_found());
    }
    super::threads::sees_threads(&a, &s, &id).await?;
    let axum::extract::Query(q) =
        q.map_err(|e| ApiError::bad_request("invalid_args", e.body_text()))?;
    if let Some(cid) = q.comment_id.as_deref()
        && !clax_core::is_ulid(cid)
    {
        return Err(ApiError::bad_request(
            "invalid_args",
            "comment_id must be a comment ID",
        ));
    }
    let limit = match q.limit {
        None => DEFAULT_SNIPPET_LIMIT,
        Some(0) => {
            return Err(ApiError::bad_request(
                "invalid_args",
                "limit must be at least 1",
            ));
        }
        Some(n) if n > MAX_SNIPPET_LIMIT => {
            return Err(ApiError::bad_request(
                "invalid_args",
                format!("limit must be at most {MAX_SNIPPET_LIMIT}"),
            ));
        }
        Some(n) => n,
    };
    let vf = clax_http::views::thread::VisFor::of(&a.caller, &s);
    let hosted = s.hosted.is_some();
    let comment_id = q.comment_id;
    let snippet = s
        .store_call(move |st| {
            if !super::external_info::is_visible(st, &id, hosted)? {
                return Err(clax_core::CoreError::NotFound);
            }
            let thread = super::threads::thread_of(st, &id, &tid)?;
            let vis = vf.build(st)?;
            if let Some(cid) = comment_id.as_deref() {
                let cm = thread
                    .comments
                    .iter()
                    .find(|c| c.id == cid)
                    .ok_or(clax_core::CoreError::NotFound)?;
                if !vis.allows_comment(id.as_str(), cm) {
                    return Err(clax_core::CoreError::NotFound);
                }
            }
            let mut snippet =
                st.thread_toolpath_snippet(&id, &tid, comment_id.as_deref(), limit)?;
            vis.filter_turn_snippet(id.as_str(), &tid, &mut snippet);
            Ok(snippet)
        })
        .await?;
    let mut res = axum::Json(snippet).into_response();
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(res)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use std::io::Write;

    fn limits(stall: Duration) -> Exports {
        Exports::with_limits(stall, Duration::from_secs(600))
    }

    /// The body of `res`, or the error that ended it.
    async fn body(res: axum::response::Response) -> Result<Vec<u8>, String> {
        axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .map(|b| b.to_vec())
            .map_err(|e| e.to_string())
    }

    /// A job on a blocking thread that writes `bytes` bytes, then does
    /// `then`.
    fn job(
        bytes: usize,
        then: fn() -> clax_core::Result<()>,
    ) -> impl FnOnce(ChunkWriter) -> tokio::task::JoinHandle<clax_core::Result<()>> {
        move |mut w| {
            tokio::task::spawn_blocking(move || {
                w.write_all(&vec![b'x'; bytes])?;
                then()?;
                w.flush()?;
                Ok(())
            })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_whole_export_ends_cleanly() {
        let res = stream_export(
            "application/json",
            &limits(Duration::from_secs(60)),
            job(200_000, || Ok(())),
        )
        .await
        .unwrap();
        assert_eq!(body(res).await.unwrap().len(), 200_000);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failure_before_the_first_chunk_is_an_error_status() {
        let e = stream_export(
            "application/json",
            &limits(Duration::from_secs(60)),
            job(100, || {
                Err(clax_core::CoreError::invalid(
                    "unknown_session",
                    "no session",
                ))
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_error_after_the_first_chunk_aborts_the_body() {
        let res = stream_export(
            "application/json",
            &limits(Duration::from_secs(60)),
            job(200_000, || Err(clax_core::CoreError::TaskFailed)),
        )
        .await
        .unwrap();
        assert!(body(res).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_panic_after_the_first_chunk_aborts_the_body() {
        let res = stream_export(
            "application/json",
            &limits(Duration::from_secs(60)),
            job(200_000, || panic!("a bug in the export")),
        )
        .await
        .unwrap();
        assert!(body(res).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stalled_reader_ends_the_export_and_aborts_the_body() {
        // With no room to wait for, the job gives up as soon as the queue
        // is full, which it is: nothing reads the body until it has ended.
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let res = stream_export("application/json", &limits(Duration::ZERO), move |mut w| {
            tokio::task::spawn_blocking(move || {
                let piece = vec![b'x'; EXPORT_CHUNK];
                let out = (0..40)
                    .try_for_each(|_| w.write_all(&piece))
                    .and_then(|()| w.flush());
                let _ = done_tx.send(out.is_err());
                out?;
                Ok(())
            })
        })
        .await
        .unwrap();
        assert!(done_rx.await.unwrap(), "the job gave up on its reader");
        assert!(body(res).await.is_err());
    }

    #[test]
    fn flags_are_true_or_false() {
        assert!(export_query("pretty=true&no_text=false").is_ok());
        for q in ["pretty=1", "no_text=0", "pretty=yes", "pretty"] {
            assert!(export_query(q).is_err(), "{q}");
        }
    }
}
