//! Long-lived state, as a run reaches it: the core surface `kept`
//! (`src/kept.d.ts`, [`KeptProvider`]), which a run started on a state is
//! bound to ([`StoredBinding::kept`]: the clax's artifact and the state's
//! name), and whose two operations a script reaches only through its
//! global `kept` (`clax_bot_sandbox`, "Long-lived state"). The rules are
//! the Pack API reference's, section 13
//! (`docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`).
//!
//! # A run on a state
//!
//! - **The run records the state** in its bindings: a binding of
//!   [`KEPT_SURFACE`] whose scope is `{"artifact", "name"}`, beside
//!   `clax`'s ([`bindings`]). A run without one has no `kept`: its
//!   scripts are given no snapshot, and their sandbox has no global
//!   `kept`.
//! - **Each script step begins with a snapshot** ([`KeptProvider`]'s
//!   `begin`): every part of the state as committed then, each with its
//!   version, read through the host ([`BotHost::kept_read`], which checks
//!   the run may still use the state) and kept with the open step
//!   (`Store::set_step_kept_once`), so a step executed again (a crash, a
//!   park, a failed commit) begins with the same snapshot whatever was
//!   committed since. The script is given it as
//!   `clax_bot_sandbox::Script::kept` ([`StepSession::kept`]). The step's
//!   commit clears it, and its payload keeps, under `kept`, the state's
//!   `name`, the parts and versions it `began` with, those its calls
//!   `read`, and those they `committed` (a version of `null`: deleted),
//!   never their values.
//! - **`kept.read`** answers the parts named, in order, each `{part,
//!   version, value}` or `{part, version: null}`, after the host checks
//!   the run may still use the state. It is journaled by this provider
//!   before the script sees the answer ([`Journal::Written`]), so that a
//!   step executed again is answered the same values, calls its `fn` as
//!   many times, and makes the same commits: an answer that could not be
//!   journaled is never given ([`Answer::unwritten`], `internal`), and the
//!   step made again reads again.
//! - **`kept.commit`** writes the parts named, each pinned to the version
//!   read, all or none, in the artifact's own store under the call's
//!   operation ID ([`BotHost::plan_kept_commit`]): the journal's answer or
//!   the host's guard first, the write, then the journal entry with no
//!   check (`Store::app_write_begin`, `Store::journal_app_write`): the
//!   run's right is decided before the write, and once the write has
//!   landed its answer is the call's. A commit made again after a crash
//!   between the write and its entry writes nothing more and answers what
//!   it answered. A refusal before the write is journaled by the run loop,
//!   as any refusal is; a failure once the write may have landed
//!   ([`CODE_UNJOURNALED`]) is answered to no one and journaled by no one
//!   ([`Answer::abandoned`]): the attempt is abandoned, and the step made
//!   again is answered from the artifact's store. A snapshot that cannot
//!   be read for a while fails the tick; only one the run may not use, or
//!   cannot hold ([`ends_the_run`]), ends the run.
//!
//! # Checks and refusals, in order
//!
//! Each call's arguments are checked against `src/kept.d.ts`, then here,
//! before the host is asked: `invalid_args` for no part, more parts than
//! one batch of the store takes ([`MAX_BATCH`]), a name that is not a
//! part's ([`clax_store::app_data::kept::check_part_name`]) or a name
//! given twice; for a commit, lists of different lengths, a version that
//! is neither `null` nor a whole number from 1, or a delete that carries
//! a value. Then the host: `forbidden` when the run may no longer use the
//! state (`Store::check_kept_in`, checked again in the transaction just
//! before a commit's write). Then the store: `conflict` when a pin does not hold
//! (the script's `kept.update` tries again), `invalid` for a value over
//! [`clax_store::app_data::kept::MAX_KEPT_PART_BYTES`],
//! `resource_exhausted` for a state that would hold more than
//! [`clax_store::docs::MAX_UNLIMITED_QUERY_BYTES`] together, and
//! `quota_exceeded` when the artifact's documents and parts together
//! would pass [`clax_store::docs::MAX_DOCS`].

use crate::api::CODE_BAD_ARGS;
use crate::host::{BotHost, OpCtx};
use crate::run::bot_ctx;
use crate::surface::{
    Answer, Call, End, Fields, Journal, RunInfo, StepCx, StepEnd, StepParts, StepSession,
    SurfaceProvider, recorded,
};
use clax_bot_sandbox::HostError;
use clax_core::CoreError;
use clax_store::Store;
use clax_store::app_data::kept::check_part_name;
use clax_store::app_data::{KeptPart, KeptPin, KeptWrite, KeptWritten};
use clax_store::bot_runs::{Bindings, BindingsError, Run, StoredBinding};
use clax_store::docs::MAX_BATCH;
use clax_surface::{Author, Definition, Limits};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

pub use clax_store::bot_runs::{KEPT_OPS, KEPT_SURFACE};

/// The file of the surface [`KeptProvider`] provides.
pub const SURFACE: &str = include_str!("kept.d.ts");

static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    clax_surface::parse(SURFACE, Author::Clax, &Limits::default())
        .unwrap_or_else(|e| panic!("crates/clax-bot/src/kept.d.ts: {e}"))
});

/// The prompt piece a run started on a long-lived state reads, after the
/// rest of its system prompt (`src/kept.prompt.md`): the declaration of
/// the script's global `kept` and its rules, its bounds the store's
/// ([`clax_store::app_data::kept::MAX_KEPT_PART_BYTES`], [`MAX_BATCH`]).
#[must_use]
pub fn prompt() -> String {
    include_str!("kept.prompt.md")
        .replace(
            "{part_bytes}",
            &clax_store::app_data::kept::MAX_KEPT_PART_BYTES.to_string(),
        )
        .replace("{max_parts}", &MAX_BATCH.to_string())
}

/// The name of [`prompt`]'s piece among a system prompt's pieces.
pub const PROMPT_PIECE: &str = "kept";

/// The definition of [`KEPT_SURFACE`], `src/kept.d.ts`.
#[must_use]
pub fn definition() -> &'static Definition {
    &DEFINITION
}

/// The bindings of a run of Clax's own kind on `artifact_id`, with web
/// grant `web`, started on its long-lived state `name`: `clax`'s binding
/// of version 2 ([`crate::joins::clax_binding`]), the bindings of the
/// joins `joined` in their order, and the state's ([`StoredBinding::kept`])
/// last.
///
/// # Errors
/// What [`Bindings::bound`] refuses: a joined binding of the surface
/// `kept` or `clax`.
pub fn bindings(
    artifact_id: &str,
    web: &str,
    name: &str,
    joined: Vec<StoredBinding>,
) -> Result<Bindings, BindingsError> {
    let mut all = vec![crate::joins::clax_binding(artifact_id, web)];
    all.extend(joined);
    all.push(StoredBinding::kept(artifact_id, name));
    Bindings::bound(all)
}

/// The host error for a store error of a long-lived state's read or
/// commit, with the codes of the Pack API reference, 13.5: a pin that
/// does not hold is `conflict` naming the part and its version; a value
/// the store refuses is `invalid`; any other `Invalid` keeps its code
/// (`forbidden`, `quota_exceeded`, `resource_exhausted`, `key_reused`);
/// anything else is `internal`.
#[must_use]
pub fn kept_error(e: &CoreError) -> HostError {
    match e {
        CoreError::InBatch { path, error, .. } => match &**error {
            CoreError::DocConflict { current, .. } => HostError::new(
                "conflict",
                match current {
                    Some(v) => format!("part {path} is at version {v} now; read it again"),
                    None => format!("part {path} does not exist now; read it again"),
                },
            ),
            other => {
                let inner = kept_error(other);
                HostError::new(inner.code, format!("part {path}: {}", inner.message))
            }
        },
        CoreError::Invalid {
            code: "invalid_argument",
            message,
        } => HostError::new("invalid", message.clone()),
        CoreError::Invalid { code, message } => HostError::new(*code, message.clone()),
        CoreError::NotFound => HostError::new("not_found", "the clax is gone"),
        other if crate::host::transient(other) => {
            HostError::new("internal", other.to_string()).retryable()
        }
        other => HostError::new("internal", other.to_string()),
    }
}

/// The code of a run whose binding of `kept` names a state of another
/// artifact than the run's.
pub const CODE_KEPT_INVALID: &str = "kept_invalid";
/// The code of a step whose kept snapshot does not read as written.
pub const CODE_KEPT_UNREADABLE: &str = "kept_unreadable";
/// The code of a state too large for the script to be handed: its
/// snapshot, as the sandbox is given it, is at least the script's whole
/// memory limit ([`snapshot_fits`]).
pub const CODE_KEPT_TOO_LARGE: &str = "kept_too_large";

/// Whether a snapshot that cannot be given to a script ends the run
/// (`failed`, under its code): the run may no longer use the state
/// (`forbidden`), the clax is gone (`not_found`), the run's state or the
/// step's snapshot is not as written, or the state is too large for the
/// script. Any other failure (a transient one of the store's among them)
/// fails the tick, and the step is begun again.
#[must_use]
pub fn ends_the_run(e: &HostError) -> bool {
    !e.retryable
        && [
            "forbidden",
            "not_found",
            CODE_KEPT_INVALID,
            CODE_KEPT_UNREADABLE,
            CODE_KEPT_TOO_LARGE,
        ]
        .contains(&e.code.as_str())
}

/// That `text`, a snapshot as the sandbox is given it
/// (`clax_bot_sandbox::Script::kept`), can be loaded under `limits`: the
/// script's heap must at least hold the text, so one of
/// [`clax_bot_sandbox::Limits::memory_bytes`] or more can never be. This
/// is the one bound derived from an existing limit; a state somewhat
/// under it may still end its script at the memory limit (the snapshot
/// is parsed beside the text, and the script holds its own values).
///
/// # Errors
/// [`CODE_KEPT_TOO_LARGE`], naming the state's size and the limit.
pub fn snapshot_fits(text: &str, limits: &clax_bot_sandbox::Limits) -> Result<(), HostError> {
    let bytes = text.len() as u64;
    if bytes >= limits.memory_bytes {
        return Err(HostError::new(
            CODE_KEPT_TOO_LARGE,
            format!(
                "the long-lived state is {bytes} bytes as a script is given it, and a script \
                 holds at most {} bytes: delete or shrink some of its parts",
                limits.memory_bytes
            ),
        ));
    }
    Ok(())
}

/// The code of a commit's failure after its write may have landed in the
/// artifact's store: its journal row could not be written, or the store
/// answered in a way that does not say the write did not land. A session
/// answers it [`Answer::abandoned`]: never to the script, never journaled.
pub const CODE_UNJOURNALED: &str = "commit_unjournaled";

/// `e`, a failure of a commit's plan once its write was sent to the
/// artifact's store, as [`CODE_UNJOURNALED`].
#[must_use]
pub fn after_write(e: &CoreError) -> CoreError {
    CoreError::invalid(CODE_UNJOURNALED, e.to_string())
}

/// Whether `e`, the artifact store's answer to a commit, says the commit
/// did not land: a refusal of the store's own (all or none, so nothing was
/// written). Any other failure may have come after the write.
#[must_use]
pub fn refused_by_the_store(e: &CoreError) -> bool {
    matches!(
        e,
        CoreError::InBatch { .. } | CoreError::Invalid { .. } | CoreError::NotFound
    )
}

/// What `kept.commit` answers for `written`, a commit's outcome: each
/// part's new version, or `null` for a part deleted, in order.
#[must_use]
pub fn committed_answer(written: &[KeptWritten]) -> Value {
    Value::Array(written.iter().map(|w| json!(w.version)).collect())
}

fn bad_args(op: &str, why: impl std::fmt::Display) -> HostError {
    HostError::new(CODE_BAD_ARGS, format!("{op}: {why}"))
}

/// The part names `list` holds: 1 to [`MAX_BATCH`] names of parts, each
/// once.
///
/// # Errors
/// `invalid_args`, naming what is wrong.
fn part_names(op: &str, list: &Value) -> Result<Vec<String>, HostError> {
    let Some(list) = list.as_array() else {
        return Err(bad_args(op, "the parts are a list of names"));
    };
    if list.is_empty() || list.len() > MAX_BATCH {
        return Err(bad_args(
            op,
            format!("name 1 to {MAX_BATCH} parts, as many as one batch of the store takes"),
        ));
    }
    let mut seen = HashSet::new();
    let mut names = Vec::with_capacity(list.len());
    for name in list {
        let Some(name) = name.as_str() else {
            return Err(bad_args(op, "a part's name is a string"));
        };
        check_part_name(name).map_err(|e| bad_args(op, kept_error(&e).message))?;
        if !seen.insert(name) {
            return Err(bad_args(op, format!("part {name} is named twice")));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// The writes of a `kept.commit` call's checked arguments (`parts`,
/// `versions`, `values`, `deletes`).
///
/// # Errors
/// `invalid_args`, naming what is wrong.
fn writes_of(args: &[Value]) -> Result<Vec<KeptWrite>, HostError> {
    const OP: &str = "kept.commit";
    let names = part_names(OP, args.first().unwrap_or(&Value::Null))?;
    let list = |i: usize| args.get(i).and_then(Value::as_array);
    let (Some(versions), Some(values), Some(deletes)) = (list(1), list(2), list(3)) else {
        return Err(bad_args(OP, "versions, values and deletes are lists"));
    };
    let n = names.len();
    if versions.len() != n || values.len() != n || deletes.len() != n {
        return Err(bad_args(
            OP,
            format!("{n} parts take {n} versions, {n} values and {n} deletes"),
        ));
    }
    let mut writes = Vec::with_capacity(n);
    for (i, part) in names.into_iter().enumerate() {
        let pin = match &versions[i] {
            Value::Null => KeptPin::Absent,
            v => match v.as_u64().filter(|v| *v >= 1) {
                Some(v) => KeptPin::At(v),
                None => {
                    return Err(bad_args(
                        OP,
                        format!("the version of {part} is null or a whole number from 1"),
                    ));
                }
            },
        };
        let value = match (&deletes[i], &values[i]) {
            (Value::Bool(true), Value::Null) => None,
            (Value::Bool(true), _) => {
                return Err(bad_args(OP, format!("a delete of {part} carries no value")));
            }
            (Value::Bool(false), v) => Some(v.to_string()),
            _ => {
                return Err(bad_args(
                    OP,
                    format!("the delete of {part} is true or false"),
                ));
            }
        };
        writes.push(KeptWrite { part, pin, value });
    }
    Ok(writes)
}

/// What `kept.read` answers for `names` from `parts`, the parts of them
/// that exist: one object for each name, in order.
///
/// # Errors
/// `internal` for a part whose stored text is not JSON.
fn read_answer(names: &[String], parts: Vec<KeptPart>) -> Result<Value, HostError> {
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        match parts.iter().find(|p| p.part == *name) {
            Some(p) => {
                let value: Value = serde_json::from_str(&p.json).map_err(|e| {
                    HostError::new("internal", format!("part {name} is not JSON as kept: {e}"))
                })?;
                out.push(json!({"part": name, "version": p.version, "value": value}));
            }
            None => out.push(json!({"part": name, "version": Value::Null})),
        }
    }
    Ok(Value::Array(out))
}

/// The snapshot a step began with, as the step keeps it
/// (`bot_steps.kept_json`): every part with its version and JSON text.
#[derive(Clone, Debug)]
struct Snapshot {
    parts: Vec<KeptPart>,
}

impl Snapshot {
    fn parse(text: &str) -> Result<Snapshot, HostError> {
        serde_json::from_str(text)
            .map(|parts| Snapshot { parts })
            .map_err(|e| {
                HostError::new(
                    CODE_KEPT_UNREADABLE,
                    format!("the step's snapshot is not as written: {e}"),
                )
            })
    }

    /// The JSON text the step keeps.
    fn to_text(parts: &[KeptPart]) -> String {
        serde_json::to_string(parts).unwrap_or_else(|_| "[]".into())
    }

    /// The script's `kept`, as `clax_bot_sandbox::Script::kept` takes it:
    /// an object from each part's name to its JSON text.
    fn script_text(&self) -> String {
        let map: serde_json::Map<String, Value> = self
            .parts
            .iter()
            .map(|p| (p.part.clone(), Value::String(p.json.clone())))
            .collect();
        Value::Object(map).to_string()
    }

    /// The parts' names and versions, for the step's payload.
    fn versions(&self) -> Value {
        Value::Array(
            self.parts
                .iter()
                .map(|p| json!({"part": p.part, "version": p.version}))
                .collect(),
        )
    }
}

/// The long-lived state a run's binding of [`KEPT_SURFACE`] names: the
/// artifact and the state's name, from its scope.
fn state_of(binding: &crate::surface::Binding) -> Option<(&str, &str)> {
    Some((
        binding.scope["artifact"].as_str()?,
        binding.scope["name"].as_str()?,
    ))
}

/// The core surface `kept` (see the module documentation), over the
/// server's [`BotHost`] and the store.
pub struct KeptProvider {
    store: Arc<Store>,
    host: Arc<dyn BotHost>,
}

impl std::fmt::Debug for KeptProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptProvider").finish_non_exhaustive()
    }
}

impl KeptProvider {
    /// The surface over `store` and `host`.
    #[must_use]
    pub fn new(store: Arc<Store>, host: Arc<dyn BotHost>) -> KeptProvider {
        KeptProvider { store, host }
    }

    /// The snapshot step `cx` begins with: the one the open step keeps,
    /// else every part of the state as the host reads it now, kept with
    /// the step (the first written wins). `Ok(Err)` for a read the host
    /// refused, which the script step answers for the script
    /// ([`StepSession::kept`]); `Err` for the store's errors, which fail
    /// the tick.
    async fn snapshot(
        &self,
        cx: &StepCx<'_>,
        run: &Run,
        name: &str,
    ) -> clax_core::Result<Result<Snapshot, HostError>> {
        if let Some(text) = self.store.step_kept(&run.id, cx.step)? {
            return Ok(Snapshot::parse(&text));
        }
        let parts = match self.host.kept_read(run, name, None).await {
            Ok(parts) => parts,
            Err(e) => return Ok(Err(e)),
        };
        let kept = self.store.set_step_kept_once(
            &run.id,
            cx.claim.driver(),
            cx.step,
            &Snapshot::to_text(&parts),
        )?;
        Ok(Snapshot::parse(&kept))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SurfaceProvider for KeptProvider {
    fn definition(&self) -> &Definition {
        definition()
    }

    async fn begin<'s>(&'s self, cx: StepCx<'s>) -> clax_core::Result<Box<dyn StepSession + 's>> {
        let run = self.store.run(&cx.run.id)?.ok_or(CoreError::NotFound)?;
        let (snapshot, name) = match state_of(cx.binding) {
            Some((artifact, name)) if artifact == run.artifact_id => {
                (self.snapshot(&cx, &run, name).await?, name.to_string())
            }
            _ => (
                Err(HostError::new(
                    CODE_KEPT_INVALID,
                    "the run's long-lived state is not one of its artifact's",
                )),
                String::new(),
            ),
        };
        Ok(Box::new(KeptSession {
            provider: self,
            cx,
            audit: bot_ctx(&run.person),
            run,
            name,
            snapshot,
            seen: Mutex::default(),
        }))
    }

    async fn ending(
        &self,
        _cx: StepCx<'_>,
        _end: &End,
        _result: Option<&Value>,
    ) -> clax_core::Result<Fields> {
        Ok(Fields::new())
    }

    async fn ended(
        &self,
        _run: &RunInfo,
        _end: &End,
        _result: Option<&Value>,
    ) -> Result<(), HostError> {
        Ok(())
    }
}

/// What a session's calls read and committed, as their answers say.
#[derive(Debug, Default)]
struct Seen {
    read: Vec<Value>,
    committed: Vec<Value>,
}

/// One attempt of one script step, for a run's binding of `kept`.
struct KeptSession<'s> {
    provider: &'s KeptProvider,
    cx: StepCx<'s>,
    run: Run,
    audit: clax_core::audit::AuditCtx,
    name: String,
    snapshot: Result<Snapshot, HostError>,
    seen: Mutex<Seen>,
}

impl KeptSession<'_> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes what a call to `op` that succeeded answered: the parts and
    /// versions a read gave, or those a commit of `parts` left.
    fn note(&self, op: &str, args: &[Value], answer: &Value) {
        let mut seen = self.lock();
        let Some(items) = answer.as_array() else {
            return;
        };
        if op == "kept.read" {
            for item in items {
                seen.read
                    .push(json!({"part": item["part"], "version": item["version"]}));
            }
        } else {
            let parts = args.first().and_then(Value::as_array);
            for (i, version) in items.iter().enumerate() {
                let part = parts.and_then(|p| p.get(i)).cloned().unwrap_or(Value::Null);
                seen.committed
                    .push(json!({"part": part, "version": version}));
            }
        }
    }

    /// `kept.read`: the parts named, journaled here before the script
    /// is answered.
    async fn read(&self, call: &Call<'_>) -> Answer {
        const OP: &str = "kept.read";
        let names = match part_names(OP, call.args.first().unwrap_or(&Value::Null)) {
            Ok(names) => names,
            Err(e) => return Answer::refused(e),
        };
        let parts = match self
            .provider
            .host
            .kept_read(&self.run, &self.name, Some(&names))
            .await
        {
            Ok(parts) => parts,
            Err(e) => return Answer::refused(e),
        };
        let value = match read_answer(&names, parts) {
            Ok(value) => value,
            Err(e) => return Answer::refused(e),
        };
        let unkept = |why: String| {
            Answer::unwritten(
                HostError::new(
                    "internal",
                    format!("kept.read: its answer could not be kept, so it is not given: {why}"),
                )
                .retryable(),
            )
        };
        let entry = match self.cx.claim.entry(call.place, call.op, call.raw) {
            Ok(entry) => entry.answered(true, value.clone()),
            Err(e) => return unkept(e.message),
        };
        match self.provider.store.record_bot_call(&entry) {
            Ok(held) if held.ok() => Answer::written(Ok(held.result().clone())),
            Ok(held) => Answer::written(recorded(&held)),
            Err(e) => unkept(e.to_string()),
        }
    }

    /// `kept.commit`: the writes, made by the host's plan with the
    /// place's entry.
    async fn commit(&self, call: &Call<'_>) -> Answer {
        let writes = match writes_of(call.args) {
            Ok(writes) => writes,
            Err(e) => return Answer::refused(e),
        };
        let cx = OpCtx::new(
            &self.run,
            &self.audit,
            call.place.step,
            call.place.attempt,
            call.place.seq,
        );
        let planned = async {
            let plan = self
                .provider
                .host
                .plan_kept_commit(&cx, &self.name, writes)
                .await?;
            let entry = self.cx.claim.entry(call.place, call.op, call.raw)?;
            Ok::<_, HostError>((plan, entry))
        }
        .await;
        let (plan, entry) = match planned {
            Ok(p) => p,
            Err(e) => return Answer::refused(e),
        };
        match plan(entry).await {
            Ok(j) => Answer::written(Ok(j.into_value())),
            // The write may have landed: the script is never told, and the
            // step made again is answered from the artifact's store.
            Err(CoreError::Invalid {
                code: CODE_UNJOURNALED,
                message,
            }) => Answer::abandoned(HostError::new(CODE_UNJOURNALED, message)),
            // Nothing was written: a transient failure is made again with
            // the step, a refusal is journaled.
            Err(e) if crate::host::transient(&e) => Answer::unwritten(kept_error(&e)),
            Err(e) => Answer::refused(kept_error(&e)),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl StepSession for KeptSession<'_> {
    async fn call(&self, call: Call<'_>) -> Answer {
        if self.snapshot.is_err() {
            return Answer::refused(HostError::new(
                "forbidden",
                "this run has no snapshot of its long-lived state",
            ));
        }
        let answer = match (call.op, call.replay) {
            (_, Some(entry)) => Answer::of(recorded(entry)),
            ("kept.read", None) => self.read(&call).await,
            ("kept.commit", None) => self.commit(&call).await,
            (other, None) => Answer::refused(crate::surface::no_such_operation(other)),
        };
        if let Ok(v) = answer.result() {
            self.note(call.op, call.args, v);
        }
        debug_assert!(answer.journal() != Journal::Waiting);
        answer
    }

    fn kept(&self) -> Option<Result<String, HostError>> {
        Some(
            self.snapshot
                .as_ref()
                .map(Snapshot::script_text)
                .map_err(Clone::clone),
        )
    }

    fn finish(self: Box<Self>, _end: StepEnd) -> StepParts {
        let seen = self.seen.into_inner().unwrap_or_else(|e| e.into_inner());
        let mut parts = StepParts::default();
        parts.payload.insert("name".into(), json!(self.name));
        parts.payload.insert(
            "began".into(),
            self.snapshot
                .as_ref()
                .map_or(Value::Null, Snapshot::versions),
        );
        parts.payload.insert("read".into(), Value::Array(seen.read));
        parts
            .payload
            .insert("committed".into(), Value::Array(seen.committed));
        parts
    }
}

#[warn(clippy::disallowed_methods)]
#[cfg(test)]
mod tests {
    use super::*;

    /// The definition reads, and names the two host calls the sandbox
    /// makes for `kept.update`, as the store's binding lists them.
    #[test]
    fn the_surface_has_the_sandboxs_two_host_calls() {
        let names: Vec<&str> = definition().operations().map(|o| o.name).collect();
        assert_eq!(names, KEPT_OPS);
        assert_eq!(
            KEPT_OPS,
            [clax_bot_sandbox::KEPT_READ, clax_bot_sandbox::KEPT_COMMIT]
        );
    }

    /// The checks of a commit's arguments that need no store.
    #[test]
    fn a_commits_arguments_are_checked_before_the_host_is_asked() {
        let ok = writes_of(&[
            json!(["a", "b"]),
            json!([null, 3]),
            json!([{"x": 1}, null]),
            json!([false, true]),
        ])
        .unwrap();
        assert_eq!(
            ok,
            [
                KeptWrite {
                    part: "a".into(),
                    pin: KeptPin::Absent,
                    value: Some(r#"{"x":1}"#.into())
                },
                KeptWrite {
                    part: "b".into(),
                    pin: KeptPin::At(3),
                    value: None
                },
            ]
        );
        let refused = |args: Value| {
            let args = args.as_array().unwrap().clone();
            writes_of(&args).unwrap_err().code
        };
        let too_many: Vec<String> = (0..=MAX_BATCH).map(|i| format!("p{i}")).collect();
        for args in [
            json!([[], [], [], []]),
            json!([too_many, [], [], []]),
            json!([["update"], [null], [1], [false]]),
            json!([["then"], [null], [1], [false]]),
            json!([["a/b"], [null], [1], [false]]),
            json!([["a", "a"], [null, null], [1, 1], [false, false]]),
            json!([["a"], [null, null], [1], [false]]),
            json!([["a"], [0], [1], [false]]),
            json!([["a"], [1.5], [1], [false]]),
            json!([["a"], [null], [1], [true]]),
            json!([["a"], [null], [1], [null]]),
        ] {
            assert_eq!(refused(args.clone()), CODE_BAD_ARGS, "{args}");
        }
        // `__proto__` is a part's name like any other.
        assert!(
            writes_of(&[
                json!(["__proto__"]),
                json!([null]),
                json!([1]),
                json!([false])
            ])
            .is_ok()
        );
    }

    /// A store's refusals keep the reference's codes, a pin that does
    /// not hold naming the part and its version.
    #[test]
    fn a_stores_refusal_keeps_the_references_code() {
        let batch = |error| CoreError::InBatch {
            op: 0,
            path: "queue".into(),
            error: Box::new(error),
        };
        let e = kept_error(&batch(CoreError::DocConflict {
            path: "queue".into(),
            current: Some(9),
        }));
        assert_eq!(
            (e.code.as_str(), e.message.as_str()),
            ("conflict", "part queue is at version 9 now; read it again")
        );
        assert_eq!(
            kept_error(&batch(CoreError::DocConflict {
                path: "queue".into(),
                current: None
            }))
            .code,
            "conflict"
        );
        assert_eq!(
            kept_error(&batch(clax_core::db::invalid_argument("too big"))).code,
            "invalid"
        );
        for code in [
            "forbidden",
            "quota_exceeded",
            "resource_exhausted",
            "key_reused",
        ] {
            assert_eq!(kept_error(&CoreError::invalid(code, "x")).code, code);
        }
    }
}
