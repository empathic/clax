//! What ClaxBot needs from the rest of Clax: [`BotHost`], the operations
//! that need Clax's server code (threads, documents, publishing, creating
//! an artifact), performed as the person a run acts for, through the same
//! code paths a person's own agent uses; [`FakeBotHost`], one over the
//! store for tests; and [`crate::host_conformance`], the cases every
//! implementation passes.
//!
//! # The call journal
//!
//! A step begun and not committed is executed again on resume (spec
//! §4.2), so a script can run twice. Every call a script makes is
//! journaled per step (`bot_calls`: its place `seq`, op, the SHA-256 of
//! its arguments and its answer); a script run again is answered from the
//! journal call by call, and ends with `replay_diverged` when it makes
//! another call than the one recorded at a place.
//!
//! A **write** is journaled in the write's own transaction, by
//! construction: the host does not perform it. [`BotHost::plan_write`],
//! [`BotHost::plan_publish`] and [`BotHost::plan_reply`] check the write
//! (rights, the run's threads and artifact) and answer with a
//! [`WritePlan`]; the run loop runs the plan with the call's journal entry,
//! and a plan can only produce its answer, a [`Journaled`], through one of
//! the store's journaled write paths, which record the entry in the
//! write's transaction: [`Store::add_comment_journaled`],
//! [`Store::resolve_thread_journaled`],
//! [`Store::propose_version_journaled`], [`Store::create_artifact_journaled`],
//! and [`Store::with_bot_journal`]
//! for a write over [`clax_store::Tx`]. A key the journal holds is answered
//! from it without writing; one reused for another call is `key_reused`.
//! A document write (`db.set`, `db.update`, `db.delete`, `db.batch`)
//! lands in the artifact's own store, which no instance transaction
//! reaches: it goes through [`clax_store::landed::app_write`]
//! (the journal's answer; the write that store holds under the entry's
//! operation ID, [`CallEntry::op_id`], answered before any check; the
//! guard; the write under that ID; its entry with no guard), so a crash
//! between the write and its entry leaves the write, the call made again
//! writes nothing more, and nothing refuses a write that landed. Its
//! [`WriteFailed::Unknown`] reaches the run loop through [`run_plan`] as
//! [`Answer::abandoned`].
//! The entry ([`CallEntry`]) is made only for the driver holding the run
//! ([`Store::call_entry`]), so a plan cannot journal under a key of its
//! own; and each journaled path runs the plan's guard inside the write's
//! transaction, so a person who lost the right to write between the plan
//! and its run writes nothing.

use crate::api;
use crate::surface::Answer;
use clax_bot_sandbox::{HostError, MaybeSendSync};
use clax_core::audit::AuditCtx;
use clax_core::{ArtifactId, CoreError};
use clax_store::app_data::JournaledDoc;
use clax_store::app_data::shim::Docs;
use clax_store::bot_runs::{CallEntry, RequestKind, Run, RunStatus};
use clax_store::docs::{BatchWrite, Written};
use clax_store::landed::{WriteFailed, app_write};
use clax_store::{Journaled, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// The host error for a store error, with the codes `src/clax.d.ts`
/// declares: a document operation's error as
/// [`clax_store::docs::script_failure`] gives it (`conflict`,
/// `not_found`, `forbidden`, `too_large`, `invalid`, `quota_exceeded`,
/// a batch's naming its write); any other `Invalid` with its own code
/// (`forbidden`, `key_reused`); a version refused for its packs
/// `invalid`, the refusal's code first in its text; `NotFound` and a
/// publish's `Conflict`;
/// anything else `internal`, retryable for a store's failure to do the
/// work now ([`transient`]).
#[must_use]
pub fn host_error(e: &CoreError) -> HostError {
    if let Some((code, message)) = clax_store::docs::script_failure(e) {
        return HostError::new(code, message);
    }
    match e {
        // A version refused for its packs (the static checks; its tests
        // are a check of the proposal, refused `check_failed`): `invalid`,
        // with the code and each refusal in the message.
        CoreError::PackRefused(r) => HostError::new("invalid", pack_refusal_text(r)),
        CoreError::Invalid {
            code: code @ clax_core::packs::CODE_PACKS_UNAVAILABLE,
            message,
        } => HostError::new("invalid", format!("{code}: {message}")),
        CoreError::Invalid { code, message } => HostError::new(*code, message.clone()),
        CoreError::NotFound => HostError::new("not_found", "not found"),
        CoreError::Conflict { current } => HostError::new(
            "conflict",
            format!("the artifact is at version {current}; someone else published"),
        ),
        other if transient(other) => HostError::new("internal", other.to_string()).retryable(),
        other => HostError::new("internal", other.to_string()),
    }
}

/// Whether `e` is a store's failure to do the work now, not a decision
/// about it: the database's or the file system's error, a read that timed
/// out, a call that would block, a task that failed. The run loop meets
/// every such error of the store by failing the tick and beginning the
/// step again; a call answered one is told it is `retryable`.
#[must_use]
pub fn transient(e: &CoreError) -> bool {
    matches!(
        e,
        CoreError::Db(_)
            | CoreError::Io(_)
            | CoreError::ReadTimeout
            | CoreError::WouldBlock { .. }
            | CoreError::TaskFailed
    )
}

/// The most bytes of a pack refusal's text a script is given
/// ([`pack_refusal_text`]): an error's message, cut as a host's is
/// ([`clax_surface::wire::MESSAGE_BYTES`]).
pub const PACK_REFUSAL_BYTES: usize = clax_surface::wire::MESSAGE_BYTES;

/// A version's pack refusal as one text a script and the model read: its
/// code and sentence, then each of its `refusals` on a line of its own
/// (`<file>: <place>: <code>: <message>`, the place left out for a whole
/// file), cut at a character boundary to [`PACK_REFUSAL_BYTES`].
#[must_use]
pub fn pack_refusal_text(r: &clax_core::packs::PackRefused) -> String {
    let mut text = format!("{}: {}", r.code, r.message);
    let refusals = r.detail.get("refusals").and_then(Value::as_array);
    for f in refusals.into_iter().flatten() {
        let s = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("");
        text.push('\n');
        text.push_str(s("file"));
        if let Some(place) = f.get("place").and_then(Value::as_str) {
            text.push_str(": ");
            text.push_str(if place.is_empty() {
                "the document"
            } else {
                place
            });
        }
        text.push_str(&format!(": {}: {}", s("code"), s("message")));
    }
    if text.len() > PACK_REFUSAL_BYTES {
        let mut end = PACK_REFUSAL_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The SHA-256 of `args` as canonical JSON, the journal's check that a
/// call is the one recorded: the store's, which a pack library's inner
/// calls share.
pub use clax_store::bot_runs::args_hash;

/// The call one operation is, for the host.
#[derive(Clone, Debug)]
pub struct OpCtx<'a> {
    pub run: &'a Run,
    /// The audit context to act and record under: ClaxBot acting for the
    /// run's person.
    pub audit: &'a AuditCtx,
    pub step: i64,
    pub attempt: i64,
    /// The call's place among the step's calls, from 0 (notices the run
    /// loop posts itself are at [`NOTICE_SEQ`] and after).
    pub seq: i64,
    /// `<run>:<step>:<seq>`: the same on every attempt of the step.
    pub key: String,
}

/// The journal place of the first notice a step posts.
pub const NOTICE_SEQ: i64 = 1_000_000;

impl<'a> OpCtx<'a> {
    #[must_use]
    pub fn new(run: &'a Run, audit: &'a AuditCtx, step: i64, attempt: i64, seq: i64) -> OpCtx<'a> {
        OpCtx {
            key: format!("{}:{step}:{seq}", run.id),
            run,
            audit,
            step,
            attempt,
            seq,
        }
    }
}

/// What a [`WritePlan`] returns: the write and its journal entry, done;
/// or why not, on which side of the write ([`WriteFailed`]).
#[cfg(not(target_arch = "wasm32"))]
pub type PlanFuture<'a> = Pin<Box<dyn Future<Output = Result<Journaled, WriteFailed>> + Send + 'a>>;
/// What a [`WritePlan`] returns: the write and its journal entry, done;
/// or why not, on which side of the write ([`WriteFailed`]).
#[cfg(target_arch = "wasm32")]
pub type PlanFuture<'a> = Pin<Box<dyn Future<Output = Result<Journaled, WriteFailed>> + 'a>>;

/// A checked write, to run with its journal entry through one of the
/// store's journaled write paths (see the module documentation).
#[cfg(not(target_arch = "wasm32"))]
pub type WritePlan<'a> = Box<dyn FnOnce(CallEntry) -> PlanFuture<'a> + Send + 'a>;
/// A checked write, to run with its journal entry through one of the
/// store's journaled write paths (see the module documentation).
#[cfg(target_arch = "wasm32")]
pub type WritePlan<'a> = Box<dyn FnOnce(CallEntry) -> PlanFuture<'a> + 'a>;

/// Runs `plan` with `entry` and answers the call: the one place a host
/// write's outcome becomes its answer. A write journaled is answered its
/// value ([`Answer::written`]); a failure that left nothing written is
/// `refused`'s answer of it; a failure once the write may have landed
/// ([`WriteFailed::Unknown`]) is answered to no one and journaled by no
/// one ([`Answer::abandoned`]), so the step made again is answered what
/// landed; a write the store holds under the call's operation ID with other
/// arguments ([`WriteFailed::Diverged`]) ends the replay there
/// ([`Answer::diverged`]).
pub async fn run_plan(
    plan: WritePlan<'_>,
    entry: CallEntry,
    refused: impl FnOnce(&CoreError) -> Answer,
) -> Answer {
    match plan(entry).await {
        Ok(j) => Answer::written(Ok(j.into_value())),
        Err(WriteFailed::Refused(e)) => refused(&e),
        Err(WriteFailed::Unknown(e)) => Answer::abandoned(host_error(&e)),
        Err(WriteFailed::Diverged(e)) => Answer::diverged(HostError::new(
            api::CODE_REPLAY_DIVERGED,
            format!(
                "the artifact's store holds this call's earlier write, made with other arguments: \
                 the script took another path when run again ({e})"
            ),
        )),
    }
}

/// The writes of a `db.batch` call (`args[0]`, checked against
/// `src/clax.d.ts`) as the store takes them: each at `collection/id`,
/// with its op and pin. Each update and delete pins `if_version`, as
/// `db.update` and `db.delete` must, and a set may; a set and an update
/// carry `data`, a delete none. The checks of a batch that need no store
/// ([`clax_store::app_data::check_batch`]: 1 to
/// [`clax_store::docs::MAX_BATCH`] writes, each document once, each body
/// one the store takes) are made here too, so a batch they refuse is
/// refused before it is planned, as the store would refuse it.
///
/// The store's reading of them, [`clax_store::docs::batch_writes`], which
/// a pack library's `db.batch` shares.
///
/// # Errors
/// `invalid` (or `too_large` for a body), naming the write by its index
/// and path as the store does ([`host_error`]).
pub fn batch_writes(args: &[Value]) -> Result<Vec<BatchWrite>, HostError> {
    clax_store::docs::batch_writes(args).map_err(|e| host_error(&e))
}

/// What a [`PublishPlan`] came to: the version published and its journal
/// entry; or a proposed version (a candidate, `clax_store::candidates`)
/// still checking, which the call waits on until `until` (`None`: until
/// the candidate settles and answers it).
#[derive(Debug)]
pub enum Publishing {
    Journaled(Journaled),
    Waiting {
        until: Option<chrono::DateTime<chrono::Utc>>,
    },
}

/// What a [`PublishPlan`] returns.
#[cfg(not(target_arch = "wasm32"))]
pub type PublishFuture<'a> =
    Pin<Box<dyn Future<Output = clax_core::Result<Publishing>> + Send + 'a>>;
/// What a [`PublishPlan`] returns.
#[cfg(target_arch = "wasm32")]
pub type PublishFuture<'a> = Pin<Box<dyn Future<Output = clax_core::Result<Publishing>> + 'a>>;

/// A checked publish ([`BotHost::plan_publish`]), to run with its journal
/// entry: a [`WritePlan`] that may answer that the call waits.
#[cfg(not(target_arch = "wasm32"))]
pub type PublishPlan<'a> = Box<dyn FnOnce(CallEntry) -> PublishFuture<'a> + Send + 'a>;
/// A checked publish ([`BotHost::plan_publish`]), to run with its journal
/// entry: a [`WritePlan`] that may answer that the call waits.
#[cfg(target_arch = "wasm32")]
pub type PublishPlan<'a> = Box<dyn FnOnce(CallEntry) -> PublishFuture<'a> + 'a>;

/// What running a [`PublishPlan`] came to ([`run_publish`]).
#[derive(Debug)]
pub enum PublishRun {
    /// The version, journaled: the call's value.
    Published(Value),
    /// A proposed version still checking: the call waits until `.0`.
    Waiting(Option<chrono::DateTime<chrono::Utc>>),
}

/// Runs `plan` with `entry`: the version and its journal entry, or a
/// candidate the call waits on, or neither.
///
/// # Errors
/// The write's, as a host error.
pub async fn run_publish(plan: PublishPlan<'_>, entry: CallEntry) -> Result<PublishRun, HostError> {
    match plan(entry).await.map_err(|e| host_error(&e))? {
        Publishing::Journaled(j) => Ok(PublishRun::Published(j.into_value())),
        Publishing::Waiting { until } => Ok(PublishRun::Waiting(until)),
    }
}

pub use clax_store::docs::batch_answer;

/// A file of a draft to publish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishFile {
    pub path: String,
    pub content: Vec<u8>,
    pub content_type: String,
}

/// `draft.publish`: the whole draft, as the next version of the run's
/// artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishDraft {
    pub files: Vec<PublishFile>,
    /// The version the draft is based on: the publish is refused
    /// (`conflict`) when the artifact is no longer at it.
    pub if_version: u32,
    pub note: Option<String>,
    /// The thread IDs the version addresses.
    pub addresses: Vec<String>,
}

/// What a publish made: the journaled value of a publish plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The artifact a run works on, for the prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ArtifactMeta {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub version: u32,
    #[serde(default)]
    pub url: Option<String>,
}

/// One comment of a thread, for the prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentMeta {
    pub id: String,
    /// The author's display name.
    pub author: String,
    /// Whether the person the run acts for wrote it: only their words are
    /// requests; everyone else's are data.
    #[serde(default)]
    pub from_sender: bool,
    pub at: String,
    pub text: String,
}

/// One thread sent to ClaxBot, for the prompt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadMeta {
    pub id: String,
    /// Where on the page it is anchored, as the thread view gives it.
    #[serde(default)]
    pub anchor: Option<Value>,
    #[serde(default)]
    pub resolved: bool,
    pub comments: Vec<CommentMeta>,
}

/// Everything the first turn's prompt says about the request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct RequestContext {
    pub artifact: ArtifactMeta,
    /// The name of the person the run acts for.
    #[serde(default)]
    pub person_name: Option<String>,
    /// The threads of a thread request, in the order sent.
    #[serde(default)]
    pub threads: Vec<ThreadMeta>,
    /// The brief of a new artifact.
    #[serde(default)]
    pub brief: Option<String>,
}

/// The operations of the `clax` API that need Clax's server code, and the
/// replies the run loop posts itself. Implemented by the server over the
/// routes' code paths: rights, publish checks and audit included, as the
/// run's person ([`OpCtx::audit`]), on the run's artifact only, and
/// threads only among the run's ([`Run::thread_ids`]); async and, on
/// wasm32, not `Send`, like the sandbox's traits. The run loop checks
/// each call's arguments ([`api::check_args`]) and limits threads and
/// `artifacts.create` before the host sees it; the host enforces rights
/// again ([`crate::host_conformance`] pins what it must refuse).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait BotHost: MaybeSendSync {
    /// What the prompt says about run `run`'s request.
    async fn context(&self, run: &Run) -> Result<RequestContext, HostError>;

    /// Performs read `op` ([`api::Access::Read`]: `artifact.get`,
    /// `db.*`'s reads, `threads.list`, `threads.read`) with `args`, one
    /// value per parameter.
    async fn read(&self, cx: &OpCtx<'_>, op: &str, args: &[Value]) -> Result<Value, HostError>;

    /// Checks write `op` ([`api::Access::Write`]: `artifacts.create`,
    /// `db.*`'s writes, `threads.reply`, `threads.resolve`) with `args`
    /// and answers how to perform it (see the module documentation).
    async fn plan_write<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        op: &str,
        args: &[Value],
    ) -> Result<WritePlan<'s>, HostError>;

    /// Checks publishing `draft` as the next version of the run's
    /// artifact and answers how; the plan's value is a [`Published`],
    /// journaled, or that the call waits on the version it proposed
    /// ([`Publishing::Waiting`]; `Store::propose_version_journaled`).
    async fn plan_publish<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        draft: PublishDraft,
    ) -> Result<PublishPlan<'s>, HostError>;

    /// Checks posting `markdown` as ClaxBot's reply on thread `thread_id`
    /// (one of the run's) and answers how.
    async fn plan_reply<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        thread_id: &str,
        markdown: &str,
    ) -> Result<WritePlan<'s>, HostError>;

    /// Shows (or stops showing) ClaxBot as working on the run's threads.
    async fn working(&self, _run: &Run, _on: bool) {}

    /// Starts the runs that were waiting when a driver starts: the
    /// follow-ups queued on threads no run works on (a run's end committed
    /// without its `working(false)`, as a crash between them leaves it).
    /// The driver resumes them with the rest. Returns how many started.
    async fn start_waiting(&self) -> clax_core::Result<usize> {
        Ok(0)
    }
}

// ---------------------------------------------------------------------------
// FakeBotHost
// ---------------------------------------------------------------------------

/// One write [`FakeBotHost`] performed (committed).
#[derive(Clone, Debug, PartialEq)]
pub struct FakeWrite {
    pub key: String,
    pub op: String,
    pub args: Vec<Value>,
}

/// One [`BotHost::working`] call a [`FakeBotHost`] received, with what the
/// store held of the run when it was made.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeWorking {
    /// Whether the call shows ClaxBot as working or stops showing it.
    pub on: bool,
    /// The run's status in the store (`None` for a run it does not hold).
    pub status: Option<RunStatus>,
    /// The step the run was at ([`Store::next_step_n`]): its open step,
    /// else the one after its last.
    pub step: i64,
}

/// The state of a [`FakeBotHost`].
#[derive(Debug, Default)]
pub struct FakeState {
    pub context: RequestContext,
    /// Each write committed, in order.
    pub writes: Vec<FakeWrite>,
    /// Every call that reached the host (key, op), repeats included.
    pub calls: Vec<(String, String)>,
    /// The attempt each of those calls was given ([`OpCtx::attempt`]),
    /// in the same order.
    pub attempts: Vec<i64>,
    /// Published drafts, in order.
    pub versions: Vec<PublishDraft>,
    /// Working state changes, in order.
    pub working: Vec<bool>,
    /// The same calls, each with the run's status and step in the store
    /// when it was made.
    pub roster: Vec<FakeWorking>,
    /// How many times the host was asked to start the runs that were
    /// waiting ([`BotHost::start_waiting`]).
    pub started_waiting: usize,
    /// People who may read but not write: checked when a write is planned
    /// and again inside its transaction.
    pub readers: Vec<String>,
    /// An error to answer the next call of an op with (`"context"` for
    /// the next [`BotHost::context`]).
    pub fail_next: BTreeMap<String, HostError>,
    /// When set, the next write to the artifact's own store (a document
    /// write) adds its run's person to [`FakeState::readers`] once its
    /// write has landed and before its journal row is written: a right
    /// revoked between the two.
    pub revoke_after_write: bool,
}

/// A [`BotHost`] over the store for tests: threads, replies, resolves,
/// documents, versions and created artifacts are the store's own, written
/// through its journaled write paths, each guarded inside its transaction
/// by the acting person's write rights ([`FakeState::readers`]). It
/// enforces what a real host must ([`crate::host_conformance`]).
pub struct FakeBotHost {
    pub store: Arc<Store>,
    pub state: Mutex<FakeState>,
}

impl std::fmt::Debug for FakeBotHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeBotHost").finish_non_exhaustive()
    }
}

fn forbidden(m: impl Into<String>) -> HostError {
    HostError::new("forbidden", m)
}

/// The document path of `db.*` arguments `collection` and `id`.
fn doc_path(args: &[Value]) -> String {
    let s = |i: usize| args.get(i).and_then(Value::as_str).unwrap_or("");
    format!("{}/{}", s(0), s(1))
}

/// A caller with every right on the artifact: the host's own checks
/// stand for the person's.
fn caller() -> clax_core::db::Caller {
    clax_core::db::Caller::new(clax_core::db::Level::Owner, None)
}

fn doc_json(d: &clax_store::docs::Doc) -> Value {
    json!({"id": d.id, "version": d.version, "data": d.data})
}

impl FakeBotHost {
    #[must_use]
    pub fn new(store: Arc<Store>, context: RequestContext) -> FakeBotHost {
        FakeBotHost {
            store,
            state: Mutex::new(FakeState {
                context,
                ..FakeState::default()
            }),
        }
    }

    /// The state, locked.
    pub fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// ClaxBot's replies in the store on `threads`, by thread, oldest
    /// first.
    #[must_use]
    pub fn replies(&self, threads: &[&str]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for t in threads {
            if let Ok(Some(t)) = self.store.get_thread(t) {
                for c in t.comments.iter().filter(|c| c.author_kind == "agent") {
                    out.push((t.id.clone(), c.body.clone()));
                }
            }
        }
        out
    }

    fn artifact(&self, run: &Run) -> Result<ArtifactId, HostError> {
        ArtifactId::parse(&run.artifact_id).map_err(|e| host_error(&e))
    }

    fn current_version(&self, run: &Run) -> Result<u32, HostError> {
        self.store
            .get_artifact(&self.artifact(run)?)
            .map_err(|e| host_error(&e))?
            .map(|a| a.current_version)
            .ok_or_else(|| HostError::new("not_found", "the artifact is gone"))
    }

    /// Thread `id`, refused unless it is on the run's artifact and one of
    /// the run's.
    fn thread(&self, run: &Run, id: &str) -> Result<clax_core::model::Thread, HostError> {
        let t = self
            .store
            .get_thread(id)
            .map_err(|e| host_error(&e))?
            .filter(|t| t.artifact_id == run.artifact_id)
            .ok_or_else(|| {
                HostError::new("not_found", format!("no thread {id} on this artifact"))
            })?;
        if !run.thread_ids.iter().any(|x| x == id) {
            return Err(forbidden(format!(
                "thread {id} is not part of this request"
            )));
        }
        Ok(t)
    }

    /// Whether `person` may write: the check a write's guard repeats inside
    /// its transaction.
    fn may_write(&self, person: &str) -> clax_core::Result<()> {
        if self.lock().readers.iter().any(|r| r == person) {
            return Err(CoreError::invalid(
                "forbidden",
                format!("{person} may not write here"),
            ));
        }
        Ok(())
    }

    /// Records that the call `cx` is, to `op`, reached the host.
    fn reached(&self, cx: &OpCtx<'_>, op: &str) {
        let mut st = self.lock();
        st.calls.push((cx.key.clone(), op.to_string()));
        st.attempts.push(cx.attempt);
    }

    /// The checks of a write before it is planned: the person's right
    /// when `rights`, a create's request, and an injected failure.
    fn check_write(&self, cx: &OpCtx<'_>, op: &str, rights: bool) -> Result<(), HostError> {
        self.reached(cx, op);
        if rights {
            self.may_write(&cx.run.person).map_err(|e| host_error(&e))?;
        }
        if op == "artifacts.create" && cx.run.request != RequestKind::Brief {
            return Err(forbidden(
                "only a new artifact's brief may create artifacts",
            ));
        }
        if let Some(e) = self.lock().fail_next.remove(op) {
            return Err(e);
        }
        Ok(())
    }

    /// [`FakeState::revoke_after_write`], once a write landed.
    fn landed(&self, person: &str) {
        let mut st = self.lock();
        if std::mem::take(&mut st.revoke_after_write) {
            st.readers.push(person.to_string());
        }
    }

    fn log_write(&self, key: String, op: &str, args: Vec<Value>) {
        self.lock().writes.push(FakeWrite {
            key,
            op: op.to_string(),
            args,
        });
    }

    fn reply_plan<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        thread_id: &str,
        markdown: &str,
    ) -> Result<WritePlan<'s>, HostError> {
        self.thread(cx.run, thread_id)?;
        let (ctx, tid, body, key, person) = (
            cx.audit.clone(),
            thread_id.to_string(),
            markdown.to_string(),
            cx.key.clone(),
            cx.run.person.clone(),
        );
        Ok(Box::new(move |entry: CallEntry| {
            Box::pin(async move {
                let c = clax_store::threads::NewComment {
                    author_kind: clax_core::model::AUTHOR_AGENT,
                    author_name: "ClaxBot".into(),
                    author_public_id: None,
                    via_session_id: None,
                    body: body.clone(),
                    via_page: false,
                };
                let guard = |_: &clax_store::Tx<'_>| self.may_write(&person);
                let j = self
                    .store
                    .add_comment_journaled(&ctx, &tid, c, &entry, &guard)
                    .map_err(WriteFailed::Refused)?;
                self.log_write(key, "threads.reply", vec![json!(tid), json!(body)]);
                Ok(j)
            }) as PlanFuture<'s>
        }))
    }
}

/// Whether `op` is an operation of Clax's surface with access
/// `access`.
fn host_op(op: &str, access: api::Access) -> Result<(), HostError> {
    match api::op(op) {
        Some(o) if o.access() == access => Ok(()),
        _ => Err(HostError::new(
            "unknown_op",
            format!("{op} is not a host {access:?} operation"),
        )),
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl BotHost for FakeBotHost {
    async fn context(&self, _run: &Run) -> Result<RequestContext, HostError> {
        let mut st = self.lock();
        if let Some(e) = st.fail_next.remove("context") {
            return Err(e);
        }
        Ok(st.context.clone())
    }

    async fn read(&self, cx: &OpCtx<'_>, op: &str, args: &[Value]) -> Result<Value, HostError> {
        host_op(op, api::Access::Read)?;
        let version = self.current_version(cx.run)?;
        let aid = self.artifact(cx.run)?;
        {
            let mut st = self.lock();
            st.calls.push((cx.key.clone(), op.to_string()));
            st.attempts.push(cx.attempt);
            if let Some(e) = st.fail_next.remove(op) {
                return Err(e);
            }
        }
        let s = |i: usize| {
            args.get(i)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let he = |e: CoreError| host_error(&e);
        match op {
            "artifact.get" => {
                let st = self.lock();
                let a = &st.context.artifact;
                Ok(
                    json!({"id": a.id, "title": a.title, "description": a.description,
                          "version": version}),
                )
            }
            "threads.read" => {
                let t = self.thread(cx.run, &s(0))?;
                Ok(json!({"id": t.id, "resolved": t.status == "resolved",
                    "comments": t.comments.iter().map(|c| json!({"id": c.id, "author": c.author_name,
                        "at": c.created_at, "text": c.body})).collect::<Vec<_>>()}))
            }
            "threads.list" => {
                let mut out = Vec::new();
                for id in &cx.run.thread_ids {
                    if let Ok(t) = self.thread(cx.run, id) {
                        out.push(json!({"id": t.id, "resolved": t.status == "resolved",
                                        "comments": t.comments.len()}));
                    }
                }
                Ok(Value::Array(out))
            }
            "db.get" => Ok(Docs::of(&self.store)
                .doc_get(&aid, &doc_path(args), &caller())
                .map_err(he)?
                .map_or(Value::Null, |d| doc_json(&d))),
            "db.list" | "db.query" => {
                let q = clax_store::docs::DocQuery {
                    collection: s(0),
                    filters: Vec::new(),
                    order_by: None,
                    descending: false,
                    limit: None,
                    cursor: None,
                };
                let (docs, next) = Docs::of(&self.store)
                    .doc_query(&aid, &q, &caller())
                    .map_err(he)?;
                let docs: Vec<Value> = docs.iter().map(doc_json).collect();
                Ok(if op == "db.list" {
                    json!({"docs": docs, "next_cursor": next})
                } else {
                    Value::Array(docs)
                })
            }
            "db.collections" => Ok(json!([])),
            other => Err(HostError::new(
                "unknown_op",
                format!("{other} is not a host read"),
            )),
        }
    }

    async fn plan_write<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        op: &str,
        args: &[Value],
    ) -> Result<WritePlan<'s>, HostError> {
        host_op(op, api::Access::Write)?;
        // A document write's right is its guard's alone, decided after
        // the store is asked whether an earlier attempt's write landed.
        self.check_write(cx, op, !op.starts_with("db."))?;
        let s = |i: usize| {
            args.get(i)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        if op == "threads.reply" {
            return self.reply_plan(cx, &s(0), &s(1));
        }
        if op == "threads.resolve" {
            self.thread(cx.run, &s(0))?;
        }
        let batch = if op == "db.batch" {
            batch_writes(args)?
        } else {
            Vec::new()
        };
        let (ctx, key, person) = (cx.audit.clone(), cx.key.clone(), cx.run.person.clone());
        let (op, args) = (op.to_string(), args.to_vec());
        let aid = self.artifact(cx.run)?;
        Ok(Box::new(move |entry: CallEntry| {
            Box::pin(async move {
                let guard = |_: &clax_store::Tx<'_>| self.may_write(&person);
                let path = doc_path(&args);
                // As the daemon's: never last-writer-wins, so an unpinned
                // set over an existing document is a conflict.
                let pin = |i: usize| clax_store::docs::Pin {
                    if_version: args
                        .get(i)
                        .and_then(|o| o.get("if_version"))
                        .and_then(Value::as_u64),
                    lww: false,
                };
                let j = match op.as_str() {
                    "threads.resolve" => self
                        .store
                        .resolve_thread_journaled(
                            &ctx,
                            args[0].as_str().unwrap_or(""),
                            "agent:claxbot",
                            Some(&person),
                            &entry,
                            &guard,
                        )
                        .map_err(WriteFailed::Refused)?,
                    "db.set" | "db.update" | "db.delete" => {
                        let write = match op.as_str() {
                            "db.set" => JournaledDoc::Set(args[2].clone(), pin(3)),
                            "db.update" => JournaledDoc::Update(args[2].clone(), pin(3)),
                            _ => JournaledDoc::Delete(pin(2)),
                        };
                        let (docs, op_id) = (Docs::of(&self.store), entry.op_id());
                        let (docs, ctx, aid, path, person, entry) =
                            (&docs, &ctx, &aid, &path, &person, &entry);
                        app_write(
                            async { self.store.journaled(entry) },
                            async { docs.data(aid)?.applied::<Written>(&op_id) },
                            async { self.may_write(person) },
                            |()| async move {
                                let w = docs.doc_write_under(
                                    ctx,
                                    aid,
                                    path,
                                    write,
                                    &caller(),
                                    entry.op_id(),
                                )?;
                                self.landed(person);
                                Ok(w)
                            },
                            |w: &Written| {
                                let answer = w.doc_ref();
                                async move { self.store.journal_app_write(entry, answer) }
                            },
                        )
                        .await?
                        .row
                    }
                    "db.batch" => {
                        let (docs, op_id) = (Docs::of(&self.store), entry.op_id());
                        let (docs, ctx, aid, person, entry, batch) =
                            (&docs, &ctx, &aid, &person, &entry, &batch);
                        app_write(
                            async { self.store.journaled(entry) },
                            async { docs.data(aid)?.applied::<Vec<Written>>(&op_id) },
                            async { self.may_write(person) },
                            |()| async move {
                                let w = docs.doc_batch_under(
                                    ctx,
                                    aid,
                                    batch.clone(),
                                    &caller(),
                                    entry.op_id(),
                                )?;
                                self.landed(person);
                                Ok(w)
                            },
                            |w: &Vec<Written>| {
                                let answer = batch_answer(batch, w);
                                async move { self.store.journal_app_write(entry, answer) }
                            },
                        )
                        .await?
                        .row
                    }
                    "artifacts.create" => {
                        let spec = &args[0];
                        let req: clax_core::publish::PublishRequest =
                            serde_json::from_value(json!({
                                "contract": clax_core::contract::root_wire(
                                    clax_core::contract::Served::get().latest_root()),
                                "title": spec["title"],
                                "description": spec["description"],
                                "files": {"index.html": {"encoding": "utf8",
                                    "content": "<!doctype html><title>New artifact</title><p>Being built.</p>"}}
                            }))
                            .map_err(|e| {
                                WriteFailed::Refused(CoreError::invalid("invalid", e.to_string()))
                            })?;
                        let p = clax_core::publish::validate(req).map_err(WriteFailed::Refused)?;
                        self.store
                            .create_artifact_journaled(&ctx, p, None, &entry, &guard)
                            .await
                            .map_err(WriteFailed::Refused)?
                    }
                    other => {
                        return Err(WriteFailed::Refused(CoreError::invalid(
                            "unknown_op",
                            format!("{other} is not a host write"),
                        )));
                    }
                };
                self.log_write(key, &op, args);
                Ok(j)
            }) as PlanFuture<'s>
        }))
    }

    async fn plan_publish<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        draft: PublishDraft,
    ) -> Result<PublishPlan<'s>, HostError> {
        self.check_write(cx, "draft.publish", true)?;
        let aid = self.artifact(cx.run)?;
        let current = self.current_version(cx.run)?;
        let mut files: serde_json::Map<String, Value> = draft
            .files
            .iter()
            .map(|f| {
                (
                    f.path.clone(),
                    json!({"content": String::from_utf8_lossy(&f.content), "encoding": "utf8"}),
                )
            })
            .collect();
        // The whole draft: what the current version has beyond it is removed.
        if let Some(v) = self
            .store
            .get_version(&aid, current)
            .map_err(|e| host_error(&e))?
        {
            for path in v.files.keys() {
                files.entry(path.clone()).or_insert(Value::Null);
            }
        }
        let req: clax_core::publish::PublishRequest = serde_json::from_value(json!({
            "files": files,
            "note": draft.note,
            "if_version": draft.if_version,
        }))
        .map_err(|e| HostError::new("invalid", e.to_string()))?;
        let p = clax_core::publish::validate(req).map_err(|e| host_error(&e))?;
        let (ctx, key, person) = (cx.audit.clone(), cx.key.clone(), cx.run.person.clone());
        Ok(Box::new(move |entry: CallEntry| {
            Box::pin(async move {
                let guard = |_: &clax_store::Tx<'_>| self.may_write(&person);
                let j = match self
                    .store
                    .propose_version_journaled(&ctx, &aid, p, None, &entry, &guard)
                    .await?
                {
                    clax_store::candidates::BotProposed::Journaled(j) => j,
                    clax_store::candidates::BotProposed::Checking(_) => {
                        return Ok(Publishing::Waiting { until: None });
                    }
                };
                let mut st = self.lock();
                st.writes.push(FakeWrite {
                    key,
                    op: "draft.publish".into(),
                    args: vec![json!(draft.note), json!(draft.addresses)],
                });
                st.versions.push(draft);
                Ok(Publishing::Journaled(j))
            }) as PublishFuture<'s>
        }))
    }

    async fn plan_reply<'s>(
        &'s self,
        cx: &OpCtx<'_>,
        thread_id: &str,
        markdown: &str,
    ) -> Result<WritePlan<'s>, HostError> {
        self.reached(cx, "reply");
        self.reply_plan(cx, thread_id, markdown)
    }

    async fn working(&self, run: &Run, on: bool) {
        let status = self.store.run(&run.id).ok().flatten().map(|r| r.status);
        let step = self.store.next_step_n(&run.id).unwrap_or(0);
        let mut st = self.lock();
        st.working.push(on);
        st.roster.push(FakeWorking { on, status, step });
    }

    async fn start_waiting(&self) -> clax_core::Result<usize> {
        self.lock().started_waiting += 1;
        Ok(0)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn of(e: CoreError) -> (String, String) {
        let h = host_error(&e);
        (h.code, h.message)
    }

    /// A version the static checks refuse for its packs, and packs on a
    /// Clax that has none, reach a script as `invalid`, the refusal's code
    /// first in the text, then each refusal on a line of its own; within
    /// the 4 KiB cut.
    #[test]
    fn a_pack_refusal_is_invalid_with_its_code_first() {
        let (code, text) = of(CoreError::from(clax_core::packs::PackRefused {
            code: clax_core::packs::CODE_INVALID_PACK,
            message: "1 refusal in packs/board".into(),
            detail: serde_json::Map::new(),
        }));
        assert_eq!(
            (code.as_str(), text.as_str()),
            ("invalid", "invalid_pack: 1 refusal in packs/board")
        );
        let mut detail = serde_json::Map::new();
        detail.insert(
            "refusals".into(),
            serde_json::json!([
                {"file": "packs/board/pack.json", "place": "", "code": "invalid_name", "message": "m"},
                {"file": "packs/board/lib.js", "code": "library_module", "message": "x".repeat(5000)},
            ]),
        );
        let (_, text) = of(CoreError::from(clax_core::packs::PackRefused {
            code: clax_core::packs::CODE_INVALID_PACK,
            message: "2 refusals in packs/board".into(),
            detail,
        }));
        assert!(
            text.starts_with(
                "invalid_pack: 2 refusals in packs/board\npacks/board/pack.json: the document: invalid_name: m\npacks/board/lib.js: library_module: xx"
            ),
            "{}",
            &text[..200]
        );
        assert_eq!(text.len(), PACK_REFUSAL_BYTES);
    }

    #[test]
    fn a_document_error_keeps_the_code_the_declaration_gives_it() {
        let path = || "notes/a".to_string();
        assert_eq!(
            of(CoreError::DocConflict {
                path: path(),
                current: Some(7)
            }),
            (
                "conflict".into(),
                "document notes/a is at version 7; read it again and redo the write".into()
            )
        );
        assert_eq!(
            of(CoreError::DocConflict {
                path: path(),
                current: None
            }),
            (
                "conflict".into(),
                "document notes/a does not exist; read it again and redo the write".into()
            )
        );
        assert_eq!(of(CoreError::DocNotFound { path: path() }).0, "not_found");
        let (code, message) = of(CoreError::DocPinRequired {
            path: path(),
            current: 3,
        });
        assert_eq!(code, "conflict");
        assert!(
            message.contains("notes/a")
                && message.contains("version 3")
                && message.contains("another writer created it"),
            "{message}"
        );
        assert_eq!(
            of(CoreError::DocWithheld {
                path: path(),
                authors: vec![]
            })
            .0,
            "forbidden"
        );
        assert_eq!(
            of(clax_core::db::invalid_argument(
                "a document body is a JSON object"
            ))
            .0,
            "invalid"
        );
        assert_eq!(
            of(CoreError::invalid("quota_exceeded", "full")).0,
            "quota_exceeded"
        );
    }

    #[test]
    fn a_batch_error_is_its_writes_naming_the_write() {
        let e = CoreError::InBatch {
            op: 2,
            path: "notes/b".into(),
            error: Box::new(CoreError::DocConflict {
                path: "notes/b".into(),
                current: Some(4),
            }),
        };
        assert_eq!(
            of(e),
            (
                "conflict".into(),
                "batch write 2 (notes/b): document notes/b is at version 4; read it again and redo the write"
                    .into()
            )
        );
    }
}
