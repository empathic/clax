//! ClaxBot in the server (spec
//! `docs/superpowers/specs/2026-10-21-claxbot-design.md` §4, §6): the
//! [`BotHost`] over the routes' own code paths ([`ServerHost`]), the
//! sandbox the build has ([`sandbox`]: embedded QuickJS with the
//! `native-sandbox` feature on macOS and Linux, else
//! [`UnavailableSandbox`]), and the native
//! daemon's driver ([`start_driver`]).
//!
//! The host acts as the person a run acts for, with that person's rights:
//! it reads only what they may read, only on the run's artifact, and only
//! the run's threads. On a hosted daemon those rights hold within the
//! person's reach alone (the owner's included, spec 2026-10-22 §3): an
//! artifact another person made is reached only through its share with
//! them.

use crate::routes::bot::reads_artifact;
use clax_bot::host::{
    ArtifactMeta, CommentMeta, PlanFuture, PublishDraft, PublishFuture, PublishPlan, Publishing,
    RequestContext, ThreadMeta, WritePlan, host_error,
};
use clax_bot::{BotHost, OpCtx};
use clax_bot_sandbox::{
    CancelToken, ErrorKind, Host, HostError, Limits, Sandbox, Script, ScriptOutcome,
};
use clax_core::ArtifactId;
use clax_core::rights::RightType;
use clax_http::auth::Caller;
use clax_http::state::AppState;
use clax_store::Store;
use clax_store::app_data::{AppDataOp, KeptWritten, WireCaller, WriteCtx};
use clax_store::bot_runs::CallEntry;
use clax_store::bot_runs::{RequestKind, Run};
use clax_store::candidates::BotProposed;
use clax_store::docs::Written;
use clax_store::landed::WriteFailed;
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::sync::Arc;

/// A run's pack calls: the library runtime's documents and reach
/// (`clax_bot::library::LibraryEnv`).
pub mod library;

/// Where a run's page calls go: an open page of the run's clax and person
/// (`clax_bot::page_calls::PageRoute`), through the pages' hub
/// (`AppState::bot_pages`) a daemon and a Worker each keep.
pub mod pages;

/// The sandbox of a build without one (`native-sandbox` off, Android and
/// iOS, or the Worker until it installs its own): every script ends `unavailable`
/// before it runs, so its run waits, uncharged.
pub struct UnavailableSandbox;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Sandbox for UnavailableSandbox {
    async fn run(
        &self,
        _script: &Script,
        _host: &dyn Host,
        _limits: &Limits,
        _cancel: &CancelToken,
    ) -> ScriptOutcome {
        ScriptOutcome::failed(
            ErrorKind::Unavailable,
            "this Clax was built without a script sandbox",
        )
    }
}

/// The sandbox this build runs scripts in.
pub fn sandbox() -> Arc<dyn Sandbox> {
    #[cfg(all(
        feature = "native-sandbox",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    {
        Arc::new(clax_bot_js::QuickJs::new(clax_bot::api::op_names()))
    }
    #[cfg(not(all(
        feature = "native-sandbox",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    )))]
    {
        Arc::new(UnavailableSandbox)
    }
}

/// The longest one script may keep [`sandbox`]'s engine busy under the
/// default limits: the larger of the CPU budget times the watchdog's factor
/// and its floor (`clax_bot_js::Watchdog::default`), past which the run is
/// stopped from outside; zero for a build without a sandbox, the Worker's
/// included: its sandbox is the Worker's own (`crates/clax-worker`), which
/// gives its packs' tests its watchdog's
/// (`crate::pack_tests::SandboxTests::with_case_wall`).
#[must_use]
pub fn sandbox_case_wall() -> std::time::Duration {
    #[cfg(all(
        feature = "native-sandbox",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    {
        let w = clax_bot_js::Watchdog::default();
        std::time::Duration::from_millis(Limits::default().cpu_ms)
            .saturating_mul(w.factor)
            .max(w.floor)
    }
    #[cfg(not(all(
        feature = "native-sandbox",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    )))]
    {
        std::time::Duration::ZERO
    }
}

/// The name of the engine this build runs scripts in, as a pack's test
/// results name their build (`clax_pack_run::build_key`): `quickjs` for
/// [`sandbox`]'s; on wasm32 [`WORKER_ENGINE`], the Worker's own sandbox
/// (`crates/clax-worker`), which a build for wasm32 serves alone; `none`
/// for a build without a sandbox.
#[must_use]
pub fn sandbox_engine() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        WORKER_ENGINE
    } else if cfg!(all(
        feature = "native-sandbox",
        not(any(target_os = "android", target_os = "ios"))
    )) {
        "quickjs"
    } else {
        "none"
    }
}

/// The engine of the Worker's sandbox, a V8 isolate the Worker Loader
/// loads for each script (`crates/clax-worker/src/sandbox`): a pack's
/// test results kept on the Worker are never read by a QuickJS build, nor
/// the other way round, as the two engines differ (that crate's
/// `PLATFORM_DIFFERENCES`).
pub const WORKER_ENGINE: &str = "workers-v8";

/// The [`Caller`] the person a run acts for is: the owner (by hand), or
/// the connected person by their row; `None` when they are no longer one.
///
/// # Errors
/// The store's.
pub fn person_caller(st: &Store, person: &str) -> clax_core::Result<Option<Caller>> {
    if person == OWNER {
        return Ok(Some(Caller::Owner { browser: false }));
    }
    Ok(st
        .viewer_by_public_id(person)?
        .filter(|v| v.person && v.person_revoked_at.is_none())
        .map(|viewer| Caller::Person { viewer }))
}

/// The guard of a ClaxBot document write of `run`'s, run inside the
/// instance's transactions around it: whether its person may still write
/// documents on the run's artifact.
fn bot_guard<'a>(
    st: &'a Store,
    run: &'a Run,
) -> impl Fn(&clax_store::Tx<'_>) -> clax_core::Result<()> + Send + Sync + 'a {
    move |tx: &clax_store::Tx<'_>| {
        st.check_bot_write_in(
            tx,
            &run.person,
            run.agent_grant.as_deref(),
            Some(&run.artifact_id),
            RightType::Db,
            "write",
        )
    }
}

/// Announces the documents `written` of `id` changed.
fn announce(state: &AppState, id: &ArtifactId, written: &[Written]) {
    for c in written.iter().filter_map(|w| w.change.clone()) {
        state.events.publish(clax_core::Event::Doc {
            artifact_id: id.as_str().to_string(),
            path: c.path,
            version: c.version,
            private_to: c.private_to,
            read_level: c.read_level,
            self_read: c.self_read,
        });
    }
}

/// Runs `job`, a write to an artifact's own store through
/// `clax_store::landed::app_write` and what follows it (its row, its
/// announcement), on a task of its own: a run cancelled while the write is
/// in the store stops waiting for it (the sandbox drops the host call),
/// never the write, its row or its announcement. A task that ends without
/// an outcome is `WriteFailed::Unknown`, its text `what` "stopped before
/// its outcome was recorded".
#[cfg(not(target_arch = "wasm32"))]
async fn on_own_task<T, F>(what: &str, job: F) -> Result<T, WriteFailed>
where
    F: std::future::Future<Output = Result<T, WriteFailed>> + Send + 'static,
    T: Send + 'static,
{
    own_task_outcome(what, clax_rt::spawn(job).await)
}

/// [`on_own_task`] on a Worker, where a task need not be `Send`.
#[cfg(target_arch = "wasm32")]
async fn on_own_task<T, F>(what: &str, job: F) -> Result<T, WriteFailed>
where
    F: std::future::Future<Output = Result<T, WriteFailed>> + 'static,
    T: 'static,
{
    own_task_outcome(what, clax_rt::spawn(job).await)
}

fn own_task_outcome<T>(
    what: &str,
    out: Result<Result<T, WriteFailed>, clax_rt::JoinError>,
) -> Result<T, WriteFailed> {
    out.unwrap_or_else(|e| {
        Err(WriteFailed::Unknown(clax_core::CoreError::InvalidContext(
            format!("{what} stopped before its outcome was recorded: {e}"),
        )))
    })
}

/// A host's answer to a guard's check as the guard's store error:
/// `forbidden` keeps its code, `not_found` is `NotFound`, a failure to
/// decide now (`retryable`, the store's) stays one
/// (`clax_bot::host::transient`: the script is told it may retry, and a
/// commit is made again with its step), anything else `internal`.
fn refusal(e: HostError) -> clax_core::CoreError {
    match e.code.as_str() {
        "forbidden" => clax_core::CoreError::invalid("forbidden", e.message),
        "not_found" => clax_core::CoreError::NotFound,
        _ if e.retryable => clax_core::CoreError::Io(std::io::Error::other(e.message)),
        _ => clax_core::CoreError::invalid("internal", e.message),
    }
}

/// The guard of a ClaxBot run's use of its long-lived state, run inside
/// the instance's transactions around a commit: the one rule of who may
/// ([`Store::check_kept_in`]).
fn kept_guard<'a>(
    st: &'a Store,
    run: &'a Run,
) -> impl Fn(&clax_store::Tx<'_>) -> clax_core::Result<()> + Send + Sync + 'a {
    move |tx: &clax_store::Tx<'_>| {
        st.check_kept_in(
            tx,
            &run.person,
            run.agent_grant.as_deref(),
            &run.artifact_id,
        )
    }
}

/// That a run of `person`, asked for by `agent_grant`'s agent, may be on
/// a long-lived state of artifact `aid`: the store's rule
/// ([`Store::check_kept`]), and on a hosted daemon (`hosted`) the level the
/// run writes documents at there ([`db_caller`], which an artifact beyond
/// its person's reach holds to its share) at `admin` or above, as the rule
/// asks of its rights. Asked at a run's start
/// (`crate::routes::bot::start_run`) and by the host before each read and
/// commit ([`ServerHost::check_kept`]).
///
/// # Errors
/// `forbidden`; the store's.
pub fn kept_allowed(
    st: &Store,
    hosted: bool,
    person: &str,
    agent_grant: Option<&str>,
    aid: &str,
) -> clax_core::Result<()> {
    st.check_kept(person, agent_grant, aid)?;
    if hosted {
        let level = db_caller_of(st, hosted, person, agent_grant, aid, "write")
            .map_err(|e| clax_core::CoreError::invalid("internal", e.message))?
            .level;
        if level < clax_core::db::Level::Admin {
            return Err(clax_core::CoreError::invalid(
                "forbidden",
                "the person this run acts for may not use this clax's long-lived state",
            ));
        }
    }
    Ok(())
}

/// A read [`ServerHost::read_now`] answers, or the one its artifact's own
/// store answers, and how to show that store's reply.
enum ReadNow {
    Done(Value),
    Data(ArtifactId, Box<AppDataOp>, DataRead),
}

impl ReadNow {
    fn data(id: ArtifactId, op: AppDataOp, kind: DataRead) -> ReadNow {
        ReadNow::Data(id, Box::new(op), kind)
    }
}

/// How a read of an artifact's own store shows its reply.
enum DataRead {
    /// `db.collections`: the collection names.
    Collections,
    /// `db.get`: the document, or `null`.
    Get,
    /// `db.list` (`{docs, next_cursor}`) or `db.query` (the documents).
    Page { list: bool },
}

/// The document caller a run reads (`action` `read`) or writes (`write`)
/// as: the owner's own run at the owner's level; otherwise its person,
/// at the `clax-db` level the run's rights ([`Store::bot_rights`]: its
/// person's, narrowed by the asking agent's grant) give that action at its
/// artifact (`view` where none does), the owner's agent as the owner's
/// row. On a hosted daemon (`hosted`), at an artifact beyond its person's
/// reach (another person's, the owner's own run included), the level is
/// the one the artifact's share with that person gives, never above the
/// run's rights' (`view` where none does).
fn db_caller(
    st: &Store,
    hosted: bool,
    run: &Run,
    action: &str,
) -> Result<clax_core::db::Caller, HostError> {
    db_caller_of(
        st,
        hosted,
        &run.person,
        run.agent_grant.as_deref(),
        &run.artifact_id,
        action,
    )
}

/// The document caller a run of `person`, asked for by `agent_grant`'s
/// agent, will read artifact `aid` as ([`db_caller`]): what a start reads
/// the clax's documents as before the run exists (a variant, at the start
/// of a run of a pack's agent).
///
/// # Errors
/// The store's.
pub fn reads_as(
    st: &Store,
    hosted: bool,
    person: &str,
    agent_grant: Option<&str>,
    aid: &str,
) -> clax_core::Result<clax_core::db::Caller> {
    db_caller_of(st, hosted, person, agent_grant, aid, "read")
        .map_err(|e| clax_core::CoreError::invalid("internal", e.message))
}

/// That `person` (`*owner`, or a person's public ID), asking through
/// `agent_grant`'s agent when given, may start `agent` (its name as the
/// refusal gives it), an agent of clax `aid` whose start level is `start`
/// (its agent file's `start`, or its variant's): the one rule every start
/// of a clax's agent is held to, through the API, an agent's MCP tool and
/// the page's `bot` capability alike.
///
/// Whoever answers for the clax ([`pages::answers_for`]: on a person's own
/// Clax its owner, on a hosted one its maker) and their agents meet every
/// level, `owner` included, which no one else meets. Anyone else meets
/// `start` when the level their run writes the clax's documents at
/// ([`db_caller`]'s, for `write`: their rights' `clax-db` level there, an
/// agent's narrowed by its grant, `view` where none gives one; on a hosted
/// daemon, at a clax beyond their reach, never above the clax's share with
/// them) is `start` or above. Reading the clax at all, the pack's tests
/// and admission are the start's own checks.
///
/// # Errors
/// 403 `not_permitted` naming the level `agent` starts at and the caller's;
/// the store's.
pub fn may_start(
    st: &Store,
    hosted: bool,
    person: &str,
    agent_grant: Option<&str>,
    aid: &str,
    agent: &str,
    start: clax_core::db::Level,
) -> clax_core::Result<()> {
    use clax_core::db::Level;
    if pages::answers_for(st, hosted, person, aid)? {
        return Ok(());
    }
    let agent = clax_surface::json::quoted(agent);
    if start == Level::Owner {
        return Err(clax_core::CoreError::invalid(
            "not_permitted",
            format!(
                "`{agent}` is started only by whoever answers for this clax (its owner; on a \
                 hosted Clax its maker) and their agents"
            ),
        ));
    }
    let level = db_caller_of(st, hosted, person, agent_grant, aid, "write")
        .map_err(|e| clax_core::CoreError::invalid("internal", e.message))?
        .level;
    if level >= start {
        return Ok(());
    }
    Err(clax_core::CoreError::invalid(
        "not_permitted",
        format!(
            "`{agent}` is started at level `{}` or above, and you are at `{}` on this clax",
            start.as_str(),
            level.as_str()
        ),
    ))
}

/// [`db_caller`] for a run of `person`, asked for by `agent_grant`'s
/// agent, on artifact `aid`: before the run exists, as at its start.
fn db_caller_of(
    st: &Store,
    hosted: bool,
    person: &str,
    agent_grant: Option<&str>,
    aid: &str,
    action: &str,
) -> Result<clax_core::db::Caller, HostError> {
    use clax_core::db::Level;
    use clax_core::visibility::Author;
    let rights = st
        .bot_rights(person, agent_grant)
        .map_err(|e| host_error(&e))?;
    let owner = person == OWNER;
    let maker = (!owner).then_some(person);
    let beyond = hosted
        && st.reach(aid, maker).map_err(|e| host_error(&e))? != clax_store::reach::Reach::Within;
    if rights.is_none() && !beyond {
        return Ok(clax_core::db::Caller::new(Level::Owner, None));
    }
    let own = |x: &str| st.artifact_created_by(x, maker).unwrap_or(false);
    let granted = rights.as_ref().map(|r| r.db_level(aid, action, &own));
    let level = if beyond {
        let shared = clax_http::hosted::shares_of(st, maker)
            .map_err(|e| host_error(&e))?
            .db_level(aid, action, &|_| false);
        match granted {
            None => shared,
            Some(g) => shared.zip(g).map(|(s, g)| s.min(g)),
        }
    } else {
        granted.flatten()
    }
    .unwrap_or(Level::View);
    let viewer = if owner {
        st.owner().map_err(|e| host_error(&e))?.map(|v| v.public_id)
    } else {
        Some(person.to_string())
    };
    Ok(clax_core::db::Caller {
        level,
        viewer,
        person: if owner {
            Author::Owner
        } else {
            Author::Person(person.to_string())
        },
        via_page: false,
    })
}

/// ClaxBot's [`BotHost`] over the server's state.
pub struct ServerHost {
    pub state: AppState,
    /// The driver the follow-ups a run's end starts are handed to, once
    /// one drives this host ([`driver`] sets it).
    wake: Arc<std::sync::OnceLock<Arc<dyn clax_http::bot::Runs>>>,
}

fn forbidden(what: impl Into<String>) -> HostError {
    HostError::new("forbidden", what)
}

impl ServerHost {
    /// The host over `state`.
    pub fn new(state: AppState) -> ServerHost {
        ServerHost {
            state,
            wake: Arc::default(),
        }
    }

    /// Another handle on this host.
    /// Hands the follow-ups a run's end starts to `runs` (the daemon's
    /// [`driver`] does it for its own; the Worker for its alarm's). The
    /// first call wins.
    pub fn set_runs(&self, runs: Arc<dyn clax_http::bot::Runs>) {
        let _ = self.wake.set(runs);
    }

    fn me(&self) -> ServerHost {
        ServerHost {
            state: self.state.clone(),
            wake: self.wake.clone(),
        }
    }

    /// The run's artifact, when its person may still read it.
    fn artifact(&self, st: &Store, run: &Run) -> Result<clax_core::model::Artifact, HostError> {
        let id = ArtifactId::parse(&run.artifact_id).map_err(|e| host_error(&e))?;
        let a = st
            .get_artifact(&id)
            .map_err(|e| host_error(&e))?
            .ok_or_else(|| HostError::new("not_found", "the run's artifact is gone"))?;
        let caller = person_caller(st, &run.person)
            .map_err(|e| host_error(&e))?
            .ok_or_else(|| forbidden("the person this run acts for is no longer connected"))?;
        let live = self.state.live_ids.contains(&run.artifact_id);
        let hosted = self.state.hosted.is_some();
        if !reads_artifact(st, hosted, &caller, &run.artifact_id, live)
            .map_err(|e| host_error(&e))?
            || !self.allows(st, run, RightType::Artifacts, "read")?
        {
            return Err(forbidden(
                "the person this run acts for may not read its artifact",
            ));
        }
        Ok(a)
    }

    /// One of the run's threads, on its artifact.
    fn thread(st: &Store, run: &Run, tid: &str) -> Result<clax_core::model::Thread, HostError> {
        if !run.thread_ids.iter().any(|t| t == tid) {
            return Err(HostError::new(
                "not_found",
                format!("thread {tid} is not one of this run's"),
            ));
        }
        match st.get_thread(tid).map_err(|e| host_error(&e))? {
            Some(t) if t.artifact_id == run.artifact_id => Ok(t),
            _ => Err(HostError::new("not_found", format!("no thread {tid}"))),
        }
    }

    /// Whether `c` is a comment by the run's person.
    fn by_sender(st: &Store, run: &Run, c: &clax_core::model::Comment) -> bool {
        if c.author_kind != clax_core::model::AUTHOR_VIEWER {
            return false;
        }
        let want = if run.person == OWNER {
            st.owner().ok().flatten().map(|v| v.public_id)
        } else {
            Some(run.person.clone())
        };
        want.is_some() && c.author_public_id == want
    }

    fn thread_meta(st: &Store, run: &Run, t: &clax_core::model::Thread) -> ThreadMeta {
        ThreadMeta {
            id: t.id.clone(),
            anchor: serde_json::to_value(&t.anchor).ok(),
            resolved: t.status == "resolved",
            comments: t
                .comments
                .iter()
                .map(|c| CommentMeta {
                    id: c.id.clone(),
                    author: c.author_name.clone(),
                    from_sender: Self::by_sender(st, run, c),
                    at: c.created_at.clone(),
                    text: c.body.clone(),
                })
                .collect(),
        }
    }

    fn read_now(
        &self,
        st: &Store,
        cx: &OpCtx<'_>,
        op: &str,
        args: &[Value],
    ) -> Result<ReadNow, HostError> {
        let run = cx.run;
        let a = self.artifact(st, run)?;
        let id = ArtifactId::parse(&a.id).map_err(|e| host_error(&e))?;
        let s = |i: usize| {
            args.get(i)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let dbc = db_caller(st, self.state.hosted.is_some(), run, "read")?;
        let caps = st.doc_capabilities(&id).map_err(|e| host_error(&e))?;
        match op {
            "artifact.get" => Ok(ReadNow::Done(
                json!({"id": a.id, "title": a.title, "description": a.description,
                                       "version": a.current_version}),
            )),
            "db.collections" => Ok(ReadNow::data(
                id,
                AppDataOp::Collections {
                    caps,
                    caller: Some(WireCaller::from(&dbc)),
                },
                DataRead::Collections,
            )),
            "db.get" => Ok(ReadNow::data(
                id,
                AppDataOp::Get {
                    caps,
                    path: format!("{}/{}", s(0), s(1)),
                    caller: WireCaller::from(&dbc),
                },
                DataRead::Get,
            )),
            "db.list" | "db.query" => {
                let opts = args.get(1).cloned().unwrap_or(Value::Null);
                let filters = if op == "db.query" {
                    opts.as_object()
                        .map(|o| {
                            o.iter()
                                .map(|(k, v)| json!([k, "==", v]))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let q = clax_store::docs::DocQuery {
                    collection: s(0),
                    filters: clax_store::docs::parse_where(&json!(filters))
                        .map_err(|e| host_error(&e))?,
                    order_by: None,
                    descending: false,
                    limit: if op == "db.list" {
                        opts["limit"].as_u64().map(|n| n as usize)
                    } else {
                        None
                    },
                    cursor: if op == "db.list" {
                        opts["cursor"].as_str().map(str::to_string)
                    } else {
                        None
                    },
                };
                Ok(ReadNow::data(
                    id,
                    AppDataOp::Query {
                        caps,
                        query: q,
                        caller: WireCaller::from(&dbc),
                        view: None,
                    },
                    DataRead::Page {
                        list: op == "db.list",
                    },
                ))
            }
            "threads.list" => {
                let all = args
                    .first()
                    .and_then(|o| o["include_resolved"].as_bool())
                    .unwrap_or(false);
                let mut out = Vec::new();
                for tid in &run.thread_ids {
                    let t = Self::thread(st, run, tid)?;
                    if all || t.status != "resolved" {
                        out.push(json!({"id": t.id, "resolved": t.status == "resolved",
                                        "comments": t.comments.len()}));
                    }
                }
                Ok(ReadNow::Done(Value::Array(out)))
            }
            "threads.read" => {
                let t = Self::thread(st, run, &s(0))?;
                let m = Self::thread_meta(st, run, &t);
                Ok(ReadNow::Done(
                    json!({"id": m.id, "resolved": m.resolved, "anchor": m.anchor,
                          "comments": m.comments}),
                ))
            }
            other => Err(HostError::new(
                "unknown_op",
                format!("{other} is not a host read"),
            )),
        }
    }

    async fn on_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, HostError> + Send + 'static,
    ) -> Result<T, HostError> {
        self.state
            .store
            .call(move |st| Ok(f(st)))
            .await
            .map_err(|e| host_error(&e))?
    }

    /// Whether the run holds right `action` of `kind` at its artifact
    /// (`at` none: anywhere, as `create` asks): the rights
    /// [`Store::bot_rights`] gives, its person's narrowed by the grant of
    /// the agent that asked for it, so a run never exceeds that agent; the
    /// owner's own run every right. An artifact its person made is their
    /// own. On a hosted daemon (`hosted`) an artifact must also allow it by
    /// its person's scope ([`clax_http::hosted::MemberRights::allows_at`],
    /// the owner's for the owner's run), as the person's own request
    /// there would be asked.
    fn allows_at(
        st: &Store,
        hosted: bool,
        run: &Run,
        kind: RightType,
        action: &str,
        at: Option<&str>,
    ) -> Result<bool, HostError> {
        if let (true, Some(aid)) = (hosted, at) {
            use clax_http::hosted::MemberRights;
            let scope = if run.person == OWNER {
                MemberRights::owner(st)
            } else {
                MemberRights::of_person(st, &run.person)
            }
            .map_err(|e| host_error(&e))?;
            if !scope
                .allows_at(st, (kind, action), aid)
                .map_err(|e| host_error(&e))?
            {
                return Ok(false);
            }
        }
        let rights = st
            .bot_rights(&run.person, run.agent_grant.as_deref())
            .map_err(|e| host_error(&e))?;
        let Some(rights) = rights else {
            return Ok(true);
        };
        let maker = (run.person != OWNER).then_some(run.person.as_str());
        let own = |x: &str| st.artifact_created_by(x, maker).unwrap_or(false);
        Ok(rights.allows(kind, action, at, &own))
    }

    /// [`ServerHost::allows_at`] at the run's artifact.
    fn allows(
        &self,
        st: &Store,
        run: &Run,
        kind: RightType,
        action: &str,
    ) -> Result<bool, HostError> {
        let hosted = self.state.hosted.is_some();
        Self::allows_at(st, hosted, run, kind, action, Some(&run.artifact_id))
    }

    /// Whether the run may create artifacts (its person's own, so no
    /// artifact's scope applies).
    fn allows_create(st: &Store, run: &Run) -> Result<bool, HostError> {
        Self::allows_at(st, false, run, RightType::Artifacts, "create", None)
    }

    /// That the run's person may still write `kind`'s `action` on its
    /// artifact (and read it).
    fn check_write(
        &self,
        st: &Store,
        run: &Run,
        kind: RightType,
        action: &str,
    ) -> Result<(), HostError> {
        self.artifact(st, run)?;
        if !self.allows(st, run, kind, action)? {
            return Err(forbidden(format!(
                "the person this run acts for may not {action} {} here",
                match kind {
                    RightType::Comments => "comments",
                    RightType::Artifacts => "artifacts",
                    RightType::Db => "documents",
                    _ => "this",
                }
            )));
        }
        Ok(())
    }

    /// That run `run` may still use its artifact's long-lived state: its
    /// person may read the artifact ([`ServerHost::artifact`]), the
    /// store's rule holds ([`Store::check_kept`]), and on a hosted
    /// daemon the level the run writes documents at there
    /// ([`db_caller`], which an artifact beyond its person's reach holds
    /// to its share) is `admin` or above, as the rule asks of its rights.
    fn check_kept(&self, st: &Store, run: &Run) -> Result<(), HostError> {
        self.artifact(st, run)?;
        kept_allowed(
            st,
            self.state.hosted.is_some(),
            &run.person,
            run.agent_grant.as_deref(),
            &run.artifact_id,
        )
        .map_err(|e| host_error(&e))
    }

    /// ClaxBot's name on a comment: acting for its person ("ClaxBot (for
    /// Sam)", spec §6.5).
    fn author(st: &Store, run: &Run) -> String {
        match clax_http::bot::Names::new(st).name(&run.person) {
            Ok(Some(n)) => format!("{} (for {n})", clax_http::bot::NAME),
            _ => clax_http::bot::NAME.to_string(),
        }
    }

    /// The plan of ClaxBot's reply `markdown` on the run's thread `tid`,
    /// as agent ClaxBot for its person, announced as any comment is.
    fn reply_plan<'s>(&'s self, cx: &OpCtx<'_>, tid: &str, markdown: &str) -> WritePlan<'s> {
        let (state, ctx, run, tid, body) = (
            self.state.clone(),
            cx.audit.clone(),
            cx.run.clone(),
            tid.to_string(),
            markdown.to_string(),
        );
        Box::new(move |entry: CallEntry| {
            Box::pin(async move {
                let s = state.feedback_ctx();
                state
                    .store
                    .call(move |st| {
                        let c = clax_store::threads::NewComment {
                            author_kind: clax_core::model::AUTHOR_AGENT,
                            author_name: ServerHost::author(st, &run),
                            author_public_id: None,
                            via_session_id: None,
                            body,
                            via_page: false,
                        };
                        let guard = |tx: &clax_store::Tx<'_>| {
                            st.check_bot_write_in(
                                tx,
                                &run.person,
                                run.agent_grant.as_deref(),
                                Some(&run.artifact_id),
                                RightType::Comments,
                                "reply",
                            )
                        };
                        let j = st.add_comment_journaled(&ctx, &tid, c, &entry, &guard)?;
                        announce_thread(&s, st, &tid);
                        Ok(j)
                    })
                    .await
                    .map_err(WriteFailed::Refused)
            }) as PlanFuture<'s>
        })
    }
}

/// Tells the artifact's viewers thread `tid` changed (a ClaxBot reply or
/// resolve), as the thread routes do.
fn announce_thread(ctx: &clax_realtime::feedback::FeedbackCtx, st: &Store, tid: &str) {
    if let Ok(Some(t)) = st.get_thread(tid) {
        if let Some(c) = t.comments.last() {
            ctx.events.publish(clax_core::Event::Comment {
                artifact_id: t.artifact_id.clone(),
                thread_id: t.id.clone(),
                comment: json!(c),
            });
        }
        crate::routes::threads::publish_thread(ctx, st, &t);
    }
}

/// A write's pin from its options: `if_version` when given.
fn pin_of(opts: Option<&Value>) -> clax_store::docs::Pin {
    clax_store::docs::Pin {
        if_version: opts
            .and_then(|o| o.get("if_version"))
            .and_then(Value::as_u64),
        lww: false,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl BotHost for ServerHost {
    async fn context(&self, run: &Run) -> Result<RequestContext, HostError> {
        let (run, me) = (run.clone(), self.me());
        self.on_store(move |st| {
            let a = me.artifact(st, &run)?;
            let mut names = clax_http::bot::Names::new(st);
            let person_name = names.name(&run.person).map_err(|e| host_error(&e))?;
            let mut threads = Vec::new();
            for tid in &run.thread_ids {
                let t = ServerHost::thread(st, &run, tid)?;
                threads.push(ServerHost::thread_meta(st, &run, &t));
            }
            let brief = (run.request == RequestKind::Brief)
                .then(|| {
                    threads
                        .first()
                        .and_then(|t| t.comments.first())
                        .map(|c| c.text.clone())
                })
                .flatten();
            if run.request == RequestKind::Brief {
                threads.clear();
            }
            Ok(RequestContext {
                artifact: ArtifactMeta {
                    url: Some(format!("{}/a/{}", me.state.browser_base, a.id)),
                    id: a.id,
                    title: a.title,
                    description: a.description,
                    version: a.current_version,
                },
                person_name,
                threads,
                brief,
            })
        })
        .await
    }

    async fn read(&self, cx: &OpCtx<'_>, op: &str, args: &[Value]) -> Result<Value, HostError> {
        let me = self.me();
        let (run, audit) = (cx.run.clone(), cx.audit.clone());
        let (step, attempt, seq) = (cx.step, cx.attempt, cx.seq);
        let (op, args) = (op.to_string(), args.to_vec());
        let now = self
            .on_store(move |st| {
                let cx = OpCtx::new(&run, &audit, step, attempt, seq);
                me.read_now(st, &cx, &op, &args)
            })
            .await?;
        let (id, data_op, kind) = match now {
            ReadNow::Done(v) => return Ok(v),
            ReadNow::Data(id, data_op, kind) => (id, data_op, kind),
        };
        let reply = self
            .state
            .app_data
            .call(&id, *data_op)
            .await
            .map_err(|e| host_error(&e))?;
        let doc =
            |d: clax_store::docs::Doc| json!({"id": d.id, "version": d.version, "data": d.data});
        let got = match kind {
            DataRead::Collections => reply
                .into_collections()
                .map(|cs| json!(cs.into_iter().map(|(c, _)| c).collect::<Vec<_>>())),
            DataRead::Get => reply
                .into_doc()
                .map(|d| d.map_or(Value::Null, |(d, _)| doc(d))),
            DataRead::Page { list } => reply.into_page().map(|p| {
                let docs: Vec<Value> = p.docs.into_iter().map(doc).collect();
                if list {
                    json!({"docs": docs, "next_cursor": p.next_cursor})
                } else {
                    Value::Array(docs)
                }
            }),
        };
        got.map_err(|e| host_error(&e))
    }

    async fn plan_write<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        op: &str,
        args: &[Value],
    ) -> Result<WritePlan<'s>, HostError> {
        let s = |i: usize| {
            args.get(i)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let run = cx.run.clone();
        match op {
            "threads.reply" | "threads.resolve" => {
                let (me, r, tid) = (self.me(), run.clone(), s(0));
                let action = if op == "threads.reply" {
                    "reply"
                } else {
                    "resolve"
                };
                self.on_store(move |st| {
                    me.check_write(st, &r, RightType::Comments, action)?;
                    ServerHost::thread(st, &r, &tid).map(|_| ())
                })
                .await?;
                if op == "threads.reply" {
                    return Ok(self.reply_plan(cx, &s(0), &s(1)));
                }
                let (state, ctx, tid) = (self.state.clone(), cx.audit.clone(), s(0));
                Ok(Box::new(move |entry: CallEntry| {
                    Box::pin(async move {
                        let st2 = state.feedback_ctx();
                        state
                            .store
                            .call(move |st| {
                                let guard = |tx: &clax_store::Tx<'_>| {
                                    st.check_bot_write_in(
                                        tx,
                                        &run.person,
                                        run.agent_grant.as_deref(),
                                        Some(&run.artifact_id),
                                        RightType::Comments,
                                        "resolve",
                                    )
                                };
                                let j = st.resolve_thread_journaled(
                                    &ctx,
                                    &tid,
                                    clax_http::bot::ACTOR_ID,
                                    Some(&run.person),
                                    &entry,
                                    &guard,
                                )?;
                                announce_thread(&st2, st, &tid);
                                Ok(j)
                            })
                            .await
                            .map_err(WriteFailed::Refused)
                    }) as PlanFuture<'s>
                }))
            }
            "db.set" | "db.update" | "db.delete" | "db.batch" => {
                // A batch's writes, checked as every store checks them. The
                // run's right is the plan's guard alone, decided after the
                // store is asked whether an earlier attempt's write landed.
                let batch = if op == "db.batch" {
                    Some(clax_bot::host::batch_writes(args)?)
                } else {
                    None
                };
                let (me, state, ctx, op, args) = (
                    self.me(),
                    self.state.clone(),
                    cx.audit.clone(),
                    op.to_string(),
                    args.to_vec(),
                );
                Ok(Box::new(move |entry: CallEntry| {
                    Box::pin(on_own_task("the write", async move {
                        let id =
                            ArtifactId::parse(&run.artifact_id).map_err(WriteFailed::Refused)?;
                        let s = |i: usize| {
                            args.get(i)
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string()
                        };
                        let path = format!("{}/{}", s(0), s(1));
                        let hosted = state.hosted.is_some();
                        let (data, op_id) = (&state.app_data, entry.op_id());
                        let (id_ref, batch_ref, args, ctx) = (&id, &batch, &args, &ctx);
                        let (e, r, i) = (entry.clone(), run.clone(), id.clone());
                        let landed = clax_store::landed::app_write(
                            state.store.call(move |st| st.journaled(&e)),
                            async {
                                let reply = data
                                    .call(id_ref, AppDataOp::Applied { op: entry.op_id() })
                                    .await?;
                                Ok(match batch_ref {
                                    Some(_) => reply.into_applied::<Vec<Written>>()?,
                                    None => reply.into_applied::<Written>()?.map(|w| vec![w]),
                                })
                            },
                            state.store.call(move |st| {
                                me.check_write(st, &r, RightType::Db, "write")
                                    .map_err(refusal)?;
                                let caller = db_caller(st, hosted, &r, "write").map_err(refusal)?;
                                st.app_write_guard(&bot_guard(st, &r))?;
                                Ok((caller, st.doc_capabilities(&i)?))
                            }),
                            |(caller, caps)| async move {
                                let w = WriteCtx::of(ctx).with_op(op_id);
                                let caller = WireCaller::from(&caller);
                                let data_op = match op.as_str() {
                                    "db.batch" => AppDataOp::Batch {
                                        ctx: w,
                                        caps,
                                        writes: batch_ref.clone().unwrap_or_default(),
                                        lww: false,
                                        caller,
                                        view: None,
                                    },
                                    "db.set" => AppDataOp::Set {
                                        ctx: w,
                                        caps,
                                        path,
                                        data: args.get(2).cloned().unwrap_or(Value::Null),
                                        pin: pin_of(args.get(3)),
                                        caller,
                                    },
                                    "db.update" => AppDataOp::Update {
                                        ctx: w,
                                        caps,
                                        path,
                                        patch: args.get(2).cloned().unwrap_or(Value::Null),
                                        pin: pin_of(args.get(3)),
                                        caller,
                                        view: None,
                                    },
                                    _ => AppDataOp::Delete {
                                        ctx: w,
                                        caps,
                                        path,
                                        pin: pin_of(args.get(2)),
                                        caller,
                                    },
                                };
                                let reply = data.call(id_ref, data_op).await?;
                                match batch_ref {
                                    Some(_) => reply.into_batch(),
                                    None => reply.into_written().map(|w| vec![w]),
                                }
                            },
                            |written: &Vec<Written>| {
                                let answer = match batch_ref {
                                    Some(writes) => clax_bot::host::batch_answer(writes, written),
                                    None => written.first().map_or(Value::Null, Written::doc_ref),
                                };
                                let (store, e) = (state.store.clone(), entry.clone());
                                async move {
                                    store.call(move |st| st.journal_app_write(&e, answer)).await
                                }
                            },
                        )
                        .await?;
                        if let Some(written) = &landed.written {
                            announce(&state, &id, written);
                        }
                        Ok(landed.row)
                    })) as PlanFuture<'s>
                }))
            }
            "artifacts.create" => {
                if run.request != RequestKind::Brief {
                    return Err(forbidden(
                        "only a new artifact's brief may create artifacts",
                    ));
                }
                let r = run.clone();
                self.on_store(move |st| {
                    if r.person != OWNER && !ServerHost::allows_create(st, &r)? {
                        return Err(forbidden(
                            "the person this run acts for may not create artifacts",
                        ));
                    }
                    Ok(())
                })
                .await?;
                let spec = args.first().cloned().unwrap_or(Value::Null);
                let req: clax_core::publish::PublishRequest = serde_json::from_value(json!({
                    "title": spec["title"],
                    "description": spec["description"],
                    "files": {"index.html": {"encoding": "utf8",
                        "content": clax_core::brief::placeholder_html(
                            spec["title"].as_str().unwrap_or("New artifact"))}}
                }))
                .map_err(|e| HostError::new("invalid_args", e.to_string()))?;
                let mut p = clax_core::publish::validate(req).map_err(|e| host_error(&e))?;
                p.person = (run.person != OWNER).then(|| run.person.clone());
                let (state, ctx) = (self.state.clone(), cx.audit.clone());
                Ok(Box::new(move |entry: CallEntry| {
                    Box::pin(async move {
                        state
                            .store
                            .call_async(move |st| async move {
                                let st2 = st.clone();
                                let (person, grant) = (run.person.clone(), run.agent_grant.clone());
                                let guard = move |tx: &clax_store::Tx<'_>| {
                                    st2.check_bot_write_in(
                                        tx,
                                        &person,
                                        grant.as_deref(),
                                        None,
                                        RightType::Artifacts,
                                        "create",
                                    )
                                };
                                st.create_artifact_journaled(&ctx, p, None, &entry, &guard)
                                    .await
                            })
                            .await
                            .map_err(WriteFailed::Refused)
                    }) as PlanFuture<'s>
                }))
            }
            other => Err(HostError::new(
                "unknown_op",
                format!("{other} is not a host write"),
            )),
        }
    }

    async fn kept_read(
        &self,
        run: &Run,
        name: &str,
        parts: Option<&[String]>,
    ) -> Result<Vec<clax_store::app_data::KeptPart>, HostError> {
        let (me, r) = (self.me(), run.clone());
        self.on_store(move |st| me.check_kept(st, &r)).await?;
        let id = ArtifactId::parse(&run.artifact_id).map_err(|e| host_error(&e))?;
        self.state
            .app_data
            .call(
                &id,
                AppDataOp::KeptRead {
                    name: name.to_string(),
                    parts: parts.map(<[String]>::to_vec),
                },
            )
            .await
            .and_then(clax_store::app_data::AppDataReply::into_kept_parts)
            .map_err(|e| clax_bot::kept::kept_error(&e))
    }

    async fn kept_check(&self, run: &Run, _name: &str) -> Result<(), HostError> {
        let (me, r) = (self.me(), run.clone());
        self.on_store(move |st| me.check_kept(st, &r)).await
    }

    async fn plan_kept_commit<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        name: &str,
        writes: Vec<clax_store::app_data::KeptWrite>,
    ) -> Result<WritePlan<'s>, HostError> {
        let id = ArtifactId::parse(&cx.run.artifact_id).map_err(|e| host_error(&e))?;
        let (me, state, ctx, run, name) = (
            self.me(),
            self.state.clone(),
            cx.audit.clone(),
            cx.run.clone(),
            name.to_string(),
        );
        Ok(Box::new(move |entry: CallEntry| {
            Box::pin(on_own_task("the write", async move {
                // The state lives in the artifact's own store: the commit
                // and its journal entry go the one way such writes go.
                let (e, r, id_ref) = (entry.clone(), run.clone(), &id);
                let (data, ctx, op_id) = (&state.app_data, &ctx, entry.op_id());
                let landed = clax_store::landed::app_write(
                    state.store.call(move |st| st.journaled(&e)),
                    async {
                        state
                            .app_data
                            .call(id_ref, AppDataOp::Applied { op: entry.op_id() })
                            .await?
                            .into_applied::<Vec<KeptWritten>>()
                    },
                    state.store.call(move |st| {
                        me.check_kept(st, &r).map_err(refusal)?;
                        st.app_write_guard(&kept_guard(st, &r))
                    }),
                    move |()| async move {
                        let w = WriteCtx::of(ctx).with_op(op_id);
                        data.call(
                            id_ref,
                            AppDataOp::KeptCommit {
                                ctx: w,
                                name,
                                writes,
                            },
                        )
                        .await?
                        .into_kept_written()
                    },
                    |written: &Vec<KeptWritten>| {
                        let answer = clax_bot::kept::committed_answer(written);
                        let (store, e) = (state.store.clone(), entry.clone());
                        async move { store.call(move |st| st.journal_app_write(&e, answer)).await }
                    },
                )
                .await?;
                Ok(landed.row)
            })) as PlanFuture<'s>
        }))
    }

    async fn plan_publish<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        draft: PublishDraft,
    ) -> Result<PublishPlan<'s>, HostError> {
        let (me, run) = (self.me(), cx.run.clone());
        let r = run.clone();
        let current = self
            .on_store(move |st| {
                me.check_write(st, &r, RightType::Artifacts, "update")?;
                let id = ArtifactId::parse(&r.artifact_id).map_err(|e| host_error(&e))?;
                let a = st.get_artifact(&id).map_err(|e| host_error(&e))?;
                let files: Vec<String> = match a {
                    Some(a) => st
                        .get_version(&id, a.current_version)
                        .map_err(|e| host_error(&e))?
                        .map(|v| v.files.keys().cloned().collect())
                        .unwrap_or_default(),
                    None => Vec::new(),
                };
                Ok(files)
            })
            .await?;
        // The whole draft: what the current version has beyond it goes.
        let mut files: serde_json::Map<String, Value> = draft
            .files
            .iter()
            .map(|f| {
                use base64::Engine as _;
                let v = match std::str::from_utf8(&f.content) {
                    Ok(t) => json!({"content": t, "encoding": "utf8", "content_type": f.content_type}),
                    Err(_) => json!({"content": base64::engine::general_purpose::STANDARD.encode(&f.content),
                                     "encoding": "base64", "content_type": f.content_type}),
                };
                (f.path.clone(), v)
            })
            .collect();
        for path in current {
            files.entry(path).or_insert(Value::Null);
        }
        let addresses: Vec<String> = draft
            .addresses
            .iter()
            .filter(|t| run.thread_ids.contains(t))
            .cloned()
            .collect();
        let req: clax_core::publish::PublishRequest = serde_json::from_value(json!({
            "files": files,
            "note": draft.note,
            "if_version": draft.if_version,
            "addresses": addresses,
        }))
        .map_err(|e| HostError::new("invalid_args", e.to_string()))?;
        let p = clax_core::publish::validate(req).map_err(|e| host_error(&e))?;
        // A clax.json the draft changes or removes declares, and a change of
        // the manifest (its capabilities, its bot) is its maker's, as a
        // publish's (`admin_change`).
        let change = p.manifest_change().map_err(|e| host_error(&e))?;
        if change != clax_core::manifest::ManifestChange::Kept || p.capabilities.is_some() {
            let caps = p.capabilities.clone();
            let (aid, person) = (run.artifact_id.clone(), run.person.clone());
            let hosted = self.state.hosted.is_some();
            let id = ArtifactId::parse(&aid).map_err(|e| host_error(&e))?;
            // Who administers the artifact may change its manifest: the
            // stored clax.json is read only for one who does not.
            let administers = {
                let (aid, person) = (aid.clone(), person.clone());
                self.on_store(move |st| {
                    Ok(if person == OWNER {
                        !hosted
                            || st
                                .artifact_created_by(&aid, None)
                                .map_err(|e| host_error(&e))?
                    } else {
                        st.artifact_created_by(&aid, Some(&person))
                            .map_err(|e| host_error(&e))?
                    })
                })
                .await?
            };
            if !administers {
                // The current version's clax.json, whose other members a
                // kept file keeps.
                let file = match change {
                    clax_core::manifest::ManifestChange::Kept => None,
                    _ => {
                        let id = id.clone();
                        self.state
                            .store
                            .call_async(move |st| async move {
                                let Some(cur) = st.get_artifact(&id)? else {
                                    return Ok(None);
                                };
                                let path = clax_core::manifest::MANIFEST_PATH;
                                Ok(st
                                    .read_file_async(&id, cur.current_version, path)
                                    .await?
                                    .map(|(bytes, _)| bytes))
                            })
                            .await
                            .map_err(|e| host_error(&e))?
                    }
                };
                self.on_store(move |st| {
                    let Some(cur) = st.get_artifact(&id).map_err(|e| host_error(&e))? else {
                        return Ok(());
                    };
                    if clax_core::manifest::changes(
                        &cur.capabilities,
                        file.as_deref(),
                        caps.as_ref(),
                        &change,
                    ) {
                        return Err(HostError::new(
                            "admin_only",
                            "only the page's maker (on a local Clax, the owner too) changes its capabilities: leave clax.json as it is",
                        ));
                    }
                    Ok(())
                })
                .await?;
            }
        }
        let (state, ctx) = (self.state.clone(), cx.audit.clone());
        let publish_timeout = self.state.publish_timeout;
        Ok(Box::new(move |entry: CallEntry| {
            Box::pin(async move {
                let events = state.events.clone();
                state
                    .store
                    .call_async(move |st| async move {
                        let id = ArtifactId::parse(&run.artifact_id)?;
                        let st2 = st.clone();
                        let (person, aid, grant) = (
                            run.person.clone(),
                            run.artifact_id.clone(),
                            run.agent_grant.clone(),
                        );
                        let guard = move |tx: &clax_store::Tx<'_>| {
                            st2.check_bot_write_in(
                                tx,
                                &person,
                                grant.as_deref(),
                                Some(&aid),
                                RightType::Artifacts,
                                "update",
                            )
                        };
                        let j = match st
                            .propose_version_journaled(&ctx, &id, p, None, &entry, &guard)
                            .await?
                        {
                            BotProposed::Journaled(j) => j,
                            // Proposed: the call waits on the candidate, which
                            // the checker settles and whose settling answers
                            // it. Its wait ends with the publish's deadline;
                            // past that, when the candidate answers it.
                            BotProposed::Checking(cand) => {
                                let until = chrono::DateTime::parse_from_rfc3339(&cand.created_at)
                                    .ok()
                                    .and_then(|t| {
                                        let d = chrono::Duration::from_std(publish_timeout).ok()?;
                                        Some(t.with_timezone(&chrono::Utc) + d)
                                    })
                                    .filter(|until| *until > st.now_utc());
                                return Ok(Publishing::Waiting { until });
                            }
                        };
                        // The version is published: a read of it that fails
                        // now loses its announcement, never the publish.
                        match st.get_artifact(&id) {
                            Ok(Some(a)) => events.publish(clax_core::Event::Version {
                                artifact_id: a.id.clone(),
                                n: a.current_version,
                                by_page: false,
                                title: Some(a.title.clone()),
                                at: Some(a.updated_at.clone()),
                            }),
                            Ok(None) => {}
                            Err(e) => tracing::warn!(
                                "clax-server: a run's published version of {} is not announced: {e}",
                                id.as_str()
                            ),
                        }
                        Ok(Publishing::Journaled(j))
                    })
                    .await
                    .map_err(WriteFailed::Refused)
            }) as PublishFuture<'s>
        }))
    }

    async fn plan_reply<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        thread_id: &str,
        markdown: &str,
    ) -> Result<WritePlan<'s>, HostError> {
        let (me, r, tid) = (self.me(), cx.run.clone(), thread_id.to_string());
        self.on_store(move |st| {
            me.check_write(st, &r, RightType::Comments, "reply")?;
            ServerHost::thread(st, &r, &tid).map(|_| ())
        })
        .await?;
        Ok(self.reply_plan(cx, thread_id, markdown))
    }

    async fn start_waiting(&self) -> clax_core::Result<usize> {
        let bot = self.state.bot.clone();
        let started = self
            .state
            .store
            .call(move |st| crate::routes::bot::drain_follow_ups(st, &bot))
            .await?;
        Ok(started.len())
    }

    async fn working(&self, run: &Run, on: bool) {
        show_working(&self.state, run, on);
        if on {
            return;
        }
        // The run ended (or stopped): the people queued on its threads
        // meanwhile start their follow-ups, one thread's at a time.
        let (bot, id, wake) = (self.state.bot.clone(), run.id.clone(), self.wake.clone());
        let started = self
            .state
            .store
            .call(move |st| match st.run(&id)? {
                Some(r) => crate::routes::bot::after_run(st, &bot, &r),
                None => Ok(Vec::new()),
            })
            .await;
        match started {
            Ok(ids) => {
                if let Some(w) = wake.get() {
                    for rid in &ids {
                        w.started(rid);
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "a run's follow-up did not start"),
        }
    }
}

/// The working record a run shows on its threads, by session key
/// `claxbot:<run>` (no harness session has one).
fn working_actor(run: &Run) -> clax_core::working::Actor {
    clax_core::working::Actor {
        session_id: format!("claxbot:{}", run.id),
        harness: clax_http::bot::HANDLE.into(),
        agent: clax_http::bot::HANDLE.into(),
        name: Some(clax_http::bot::NAME.into()),
    }
}

/// Shows ClaxBot working on run `run`'s threads (`on`, renewing the
/// record each step), or stops showing it, and announces the change to the
/// artifact's viewers. The records are not journaled: the run's own
/// `bot.*` events say what it did.
pub fn show_working(state: &AppState, run: &Run, on: bool) {
    show_working_as(
        state,
        run,
        working_actor(run),
        Some("ClaxBot is working on this"),
        on,
    );
}

/// Shows run `run` of a clax's agent `agent` (`<pack>/<agent>`, or a
/// variant's path) at work on its clax (`on`), as the agent: a record of
/// its own (session `claxbot:<run>`, handle `claxbot:<agent>`, named the
/// agent), on no thread; or no longer. As [`show_working`] does.
pub fn show_agent_working(state: &AppState, run: &Run, agent: &str, on: bool) {
    let who = clax_core::working::Actor {
        session_id: format!("claxbot:{}", run.id),
        harness: clax_http::bot::HANDLE.into(),
        agent: format!("{}:{agent}", clax_http::bot::HANDLE),
        name: Some(agent.into()),
    };
    show_working_as(state, run, who, None, on);
}

fn show_working_as(
    state: &AppState,
    run: &Run,
    who: clax_core::working::Actor,
    message: Option<&str>,
    on: bool,
) {
    let changed = if on {
        // At most the cap, so the update cannot be refused.
        let threads = run
            .thread_ids
            .iter()
            .take(clax_core::working::MAX_WORKING_THREADS)
            .cloned()
            .collect();
        state
            .working
            .set(
                &who,
                &run.artifact_id,
                clax_core::working::SetWorking {
                    thread_ids: Some(threads),
                    message: message.map(str::to_string),
                    background: false,
                },
            )
            .map(|(_, changed)| changed)
            .unwrap_or_default()
    } else {
        state
            .working
            .end_session(&who.session_id, clax_core::working::End::Done)
            .0
    };
    clax_realtime::working::announce(&state.events, &state.working, &changed);
}

/// The routes' seam to a driver ([`clax_http::bot::Runs`]). On wasm32 the
/// driver is not `Send` (a Worker has one thread), so it is held in a
/// `SendWrapper` there.
#[cfg(not(target_arch = "wasm32"))]
pub struct DriverRuns(pub Arc<clax_bot::Driver>);
/// The routes' seam to a driver ([`clax_http::bot::Runs`]), on the Worker's
/// one thread.
#[cfg(target_arch = "wasm32")]
pub struct DriverRuns(pub send_wrapper::SendWrapper<Arc<clax_bot::Driver>>);

impl DriverRuns {
    /// The seam to `driver`.
    pub fn of(driver: Arc<clax_bot::Driver>) -> DriverRuns {
        #[cfg(not(target_arch = "wasm32"))]
        {
            DriverRuns(driver)
        }
        #[cfg(target_arch = "wasm32")]
        {
            DriverRuns(send_wrapper::SendWrapper::new(driver))
        }
    }
}

impl clax_http::bot::Runs for DriverRuns {
    fn started(&self, run: &str) {
        self.0.wake(run);
    }

    fn cancelled(&self, run: &str) {
        self.0.cancel(run);
    }

    fn messaged(&self, run: &str) {
        self.0.messaged(run);
    }
}

/// The driver of a daemon on `state` (native): its deps over the server's
/// host, this build's sandbox, the state's settings and keys, the store's
/// clock and the daemon's web source ([`crate::web_source::for_daemon`],
/// its fetches naming a hosted daemon's public origin, a local one's
/// nothing, and never reaching a hosted daemon's own hosts); the routes'
/// events hub.
/// Installs it as the state's run seam and returns it, not yet started.
#[cfg(not(target_arch = "wasm32"))]
pub fn driver(state: &mut AppState) -> Arc<clax_bot::Driver> {
    let hosted = state.hosted.as_ref();
    let (web, unavailable) = crate::web_source::daemon_web(
        state.store.clone(),
        state.bot.kek.clone(),
        hosted.map(|h| h.origin.as_str()),
        hosted.and_then(|h| h.sites.as_ref()).map(|s| s.domain()),
    );
    if let Some(why) = unavailable {
        state
            .bot
            .web_check
            .set(clax_bot::web::WebCheck::Unusable(why));
    }
    driver_with_web(state, web)
}

/// [`driver`], with `web` as the runs' web source.
#[cfg(not(target_arch = "wasm32"))]
pub fn driver_with_web(
    state: &mut AppState,
    web: Arc<dyn clax_bot::web::WebSource>,
) -> Arc<clax_bot::Driver> {
    let bot = state.bot.clone();
    let host = ServerHost::new(state.clone());
    let wake = host.wake.clone();
    let host: Arc<dyn BotHost> = Arc::new(host);
    let deps = clax_bot::Deps::new(
        state.store.clone(),
        crate::routes::admin::messages_client(&state.store),
        sandbox(),
        host.clone(),
        Arc::new(clax_http::bot::Settings {
            store: state.store.clone(),
            enabled: bot.enabled,
            model_takes_images: state
                .settings
                .running
                .as_ref()
                .and_then(|cfg| cfg.bot().ok())
                .is_some_and(|b| b.model_takes_images),
        }),
        bot.keys(),
        Arc::new(StoreClock(state.store.clone())),
    )
    .with_web(web);
    // A run bound to a surface a host registered calls its host through
    // the daemon's broker, which the host's routes serve
    // (`clax_http::bot_surfaces`).
    let mut deps = deps;
    let broker: Arc<dyn clax_bot::broker::CallBroker> = state.bot_surfaces.broker().clone();
    let registrations: Arc<dyn clax_bot::Resolver> = Arc::new(
        clax_bot::outside::Registrations::new(broker, deps.policy.clone()),
    );
    // A run bound to a clax's pack calls its library in the daemon's
    // sandbox (`clax_bot::library`), its documents the run's artifact's
    // as its person: on every native daemon, local or hosted.
    let page_calls = page_calls(state, deps.policy.clone());
    let libraries = pack_libraries(&mut deps, state, Some(page_calls));
    deps.providers
        .set_resolver(Arc::new(clax_bot::registry::Chain(vec![
            libraries,
            registrations,
        ])));
    let driver = Arc::new(clax_bot::Driver::new(
        clax_store::bot_runs::DriverId::mint(),
        Arc::new(deps),
        bot.events.clone(),
    ));
    let runs: Arc<dyn clax_http::bot::Runs> = Arc::new(DriverRuns::of(driver.clone()));
    let _ = wake.set(runs.clone());
    state.bot = Arc::new(clax_http::bot::Bot {
        kek: bot.kek.clone(),
        env_key: bot.env_key.as_ref().map(|k| clax_http::bot::EnvKey {
            var: k.var.clone(),
            key: clax_core::secret::Secret::new(k.key.expose().to_string()),
        }),
        enabled: bot.enabled,
        views: bot.views.clone(),
        runs,
        events: bot.events.clone(),
        catalog_url: bot.catalog_url.clone(),
        catalog_flight: bot.catalog_flight.clone(),
        // The runs have a source now: the daemon's own fetches at least,
        // unless the host said its source does more (the test fixtures).
        web_configured: if bot.web_configured.any() {
            bot.web_configured
        } else {
            clax_bot::web::WebShape {
                search: false,
                fetch: true,
            }
        },
        web_check: bot.web_check.clone(),
        admin_web_check: bot.admin_web_check.clone(),
        // The runs it drives bind the surfaces whose hosts joined their
        // artifact and are connected (`crate::routes::bot_joins`). A
        // hosted daemon has no host route, so it keeps no join and reads
        // none.
        joins: state.hosted.is_none().then(|| {
            let hub: Arc<dyn clax_http::bot_joins::JoinedSurfaces> = state.bot_surfaces.clone();
            hub
        }),
        packs: true,
    });
    driver
}

/// Where a run's page operations go, under `policy` (a driver's): the
/// operations a pack's manifest gives the open page go to an open page of
/// the run's clax and person, through the pages' hub
/// (`AppState::bot_pages`). What a host's library resolver is given
/// (`clax_bot::library::LibraryResolver::with_pages`): the daemon's
/// ([`driver_with_web`]) and the Worker's.
#[must_use]
pub fn page_calls(
    state: &AppState,
    policy: Arc<dyn clax_bot::policy::RunPolicy>,
) -> Arc<clax_bot::page_calls::PageCalls> {
    Arc::new(clax_bot::page_calls::PageCalls::new(
        state.bot_pages.broker().clone(),
        policy,
        Arc::new(pages::ServerPages::new(state.clone())),
    ))
}

/// Makes the runs `deps` drives on `state` bind the clax's packs
/// (`clax_bot::library`), as the daemon's and the Worker's drivers do: a
/// run bound to a pack calls its library in `deps.sandbox`, its documents
/// the run's artifact's as its person ([`library::ServerLibraryEnv`]); the
/// operations a pack's manifest gives the open page go through `pages`
/// (none: they answer `unavailable`); and a run told of a pack's skills
/// reads them through the core surface `skills`, from the texts kept by
/// the hash it is bound to, behind the gate of its library calls (its
/// provider registered here). Answers the resolver of pack bindings, for
/// the caller to set alone or chained with its others.
pub fn pack_libraries(
    deps: &mut clax_bot::Deps,
    state: &AppState,
    pages: Option<Arc<clax_bot::page_calls::PageCalls>>,
) -> Arc<dyn clax_bot::Resolver> {
    let env: Arc<dyn clax_bot::library::LibraryEnv> = Arc::new(library::ServerLibraryEnv::new(
        ServerHost::new(state.clone()),
    ));
    let resolver = clax_bot::library::LibraryResolver::new(
        state.store.clone(),
        env.clone(),
        deps.sandbox.clone(),
    );
    let resolver = match pages {
        Some(pages) => resolver.with_pages(pages),
        None => resolver,
    };
    deps.providers.register(
        clax_bot::skills::SKILLS_SURFACE,
        Arc::new(clax_bot::skills::SkillsProvider::new(Arc::new(
            clax_bot::skills::StoreSkills::new(state.store.clone(), env),
        ))),
    );
    Arc::new(resolver)
}

/// Which of ClaxBot's web operations are configured on this host now:
/// neither once the host knows its source cannot be used (its origin or
/// site domain names no host, or the source cannot run where it runs:
/// [`clax_http::bot::Bot::web_check`]); else those the host's source
/// performs ([`clax_http::bot::Bot::web_configured`]: both for the
/// Worker's AI binding and the daemon's test fixtures, fetch for the
/// daemon's own source), and, for a native host whose source fetches but
/// does not search on its own (the daemon's), search once the instance
/// holds a key-encryption key, a Cloudflare account ID and a sealed token
/// ([`crate::web_source::has_credentials`]), read at each call so an
/// admin's change takes effect without a restart.
///
/// # Errors
/// The store's.
pub fn web_configured(
    st: &Store,
    bot: &clax_http::bot::Bot,
) -> clax_core::Result<clax_bot::web::WebShape> {
    use clax_bot::web::WebShape;
    if bot.web_check.why().is_some() {
        return Ok(WebShape::default());
    }
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut shape = bot.web_configured;
    // Every decision on web use (a run's start, the person's and the
    // admin's views) comes here: with web use on, the host is asked to
    // check its source, which it does after the request (the Worker; the
    // daemon checks nothing).
    if shape.any() && web_on(st)? {
        bot.web_check.want();
    }
    #[cfg(not(target_arch = "wasm32"))]
    if shape.fetch && !shape.search {
        shape.search = crate::web_source::has_credentials(st, bot.kek.as_ref())?;
    }
    Ok(shape)
}

/// Whether an admin turned web search or web fetch on.
fn web_on(st: &Store) -> clax_core::Result<bool> {
    use clax_store::bot_settings::Setting;
    let on =
        |s: Setting| -> clax_core::Result<bool> { Ok(st.bot_setting(s)?.as_bool() == Some(true)) };
    Ok(on(Setting::WebSearchEnabled)? || on(Setting::WebFetchEnabled)?)
}

/// A clock reading the store's, owned.
pub struct StoreClock(pub Arc<Store>);

impl clax_core::working::Clock for StoreClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0.now_utc()
    }
}

/// Starts `driver` on a daemon: takes over the runs a previous process
/// left (a native daemon is its home's only driver) and drives runs until
/// the process ends. Returns the driving task.
#[cfg(not(target_arch = "wasm32"))]
pub fn start_driver(driver: &Arc<clax_bot::Driver>) -> clax_rt::JoinHandle<()> {
    // Its start (the orphan sweep, then the runs a previous process left)
    // wakes the driving loop for each run it queues.
    let d = driver.clone();
    clax_rt::spawn(async move {
        match d.start(true).await {
            Ok(n) if n > 0 => tracing::info!(runs = n, "resuming ClaxBot runs"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "ClaxBot runs could not be resumed"),
        }
    });
    driver.clone().spawn_forever()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    /// A guard's check that could not be decided now stays a failure to
    /// decide now, which a script is told it may retry; a refusal stays
    /// one.
    #[test]
    fn a_check_that_failed_for_now_stays_retryable() {
        let failed = refusal(HostError::new("internal", "the store is busy").retryable());
        assert!(clax_bot::host::transient(&failed), "{failed:?}");
        assert!(clax_bot::host::host_error(&failed).retryable);
        let refused = refusal(HostError::new("forbidden", "no"));
        assert!(!clax_bot::host::transient(&refused), "{refused:?}");
        assert_eq!(clax_bot::host::host_error(&refused).code, "forbidden");
    }
}
