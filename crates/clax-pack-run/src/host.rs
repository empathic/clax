//! The library host: what a library's `clax.db` calls reach (the Pack API
//! reference, sections 8.5, 8.6 and 8.9).
//!
//! Each inner call is numbered from 1 in the order it reaches the host.
//! A call whose number holds a row of the journal is answered from it,
//! before any check, when it is the call recorded there (its operation
//! and the SHA-256 of its arguments), and otherwise ends the library call
//! `replay_diverged`, whatever the library does with the error. Any other
//! call is checked, in this order, and a call a check refuses never
//! reaches the store:
//!
//! 1. its arguments against the declaration of its operation
//!    ([`library_definition`]), and a batch entry's `if_version` and a
//!    list's `limit` a whole number from 0: `invalid_args`;
//! 2. for `db.batch`, that the call made no `db.batch` before, whatever
//!    that one's outcome (a refusal of its arguments included):
//!    `one_write`; then that no call of an operation tagged `@read` runs
//!    at or above this library in its tree (section 8.10): `forbidden`;
//! 3. each collection it names against the pack's `needs` (3.2): a read a
//!    `read` pattern, each entry of a batch a `write` pattern, and no
//!    collection private to viewers under the clax's db rules:
//!    `forbidden`. `db.collections` is not checked; its answer is
//!    filtered to the collections a pattern covers (3.4);
//! 4. for a read, the [`Gate`]: whether the hash the run is pinned to is
//!    in force or serving; not asked once a write of the call's tree
//!    landed ([`Tree::landed`]);
//! 5. for `db.batch`, the pinning rule of 8.6: `invalid`, naming the
//!    entry;
//! 6. the store's own checks, through [`LibraryDocs`], each error mapped
//!    by `clax_store::docs::script_failure`. A batch goes to
//!    [`LibraryDocs::batch`], which answers a batch made again under its
//!    operation ID first, then asks the gate whether the call may write,
//!    inside the write where the store allows, then writes. Its failure
//!    says which side of the write it is on
//!    (`clax_store::landed::WriteFailed`): a refusal is the store's; a
//!    batch the store holds under the operation ID with other arguments
//!    ends the library call `replay_diverged`, as a call that differs from
//!    its row does; an outcome not known breaks the host (below).
//!
//! Its outcome, a refusal included, is kept as the call's row
//! ([`InnerJournal::keep`]), and a batch is written under the operation
//! ID of its place, so the same batch made again after a crash between
//! the write and its row answers what it answered and writes nothing.
//!
//! A gate, journal or store that fails (not a refusal) breaks the host:
//! the call and every later one reject, nothing is kept. Before the
//! call's batch reached the store, the library call then ends
//! `unavailable`, retryable: nothing was written. From the moment it
//! reached the store (unless it was refused, which wrote nothing: the
//! gate is then still asked), or once
//! a row answered it, the call's outcome is unknown
//! ([`LibraryHost::landed`]): it ends interrupted, and is to be run again
//! over the same journal, never made afresh.
//!
//! The pinning rule (8.6): each entry of a batch on a document this call
//! read pins `if_version` to the version of the call's last read of it,
//! whatever its op (a read that found no document leaves nothing to pin:
//! a set of it carries no pin, and an update or a delete of it is
//! refused); an update or a delete of a document the call did not read
//! carries a pin, which is kept as given; and a set of a document the
//! call did not read carries none, and so creates the document, which
//! the store refuses `conflict` if it exists when the batch lands. Reads
//! answered from the journal count as reads.

use crate::call::{LibraryCall, LibraryEnd, LibraryLimits, call_library_at};
use crate::deps::{Deps, Level, Tree};
use crate::docs::{InnerWrite, LibraryDocs};
use crate::journal::{InnerJournal, InnerRow, MAX_INNER_CALLS, args_hash};
use clax_bot_sandbox::{ErrorKind, Host, HostError, MaybeSendSync};
use clax_core::CoreError;
use clax_pack::collection::private;
use clax_pack::{ValidPack, covered};
use clax_store::docs::{
    Doc, MAX_UNLIMITED_QUERY_BYTES, batch_answer, batch_writes, parse_where, script_failure,
};
use clax_store::landed::WriteFailed;
use clax_surface::{Author, Definition, Limits};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};

/// The operations of a library's `clax`, as the sandbox's script carries
/// them ([`clax_bot_sandbox::Script::with_ops`]).
pub const LIBRARY_OPS: [&str; 5] = [
    "db.collections",
    "db.list",
    "db.get",
    "db.query",
    "db.batch",
];

/// The code of a second `db.batch` in one library call (8.6).
pub const CODE_ONE_WRITE: &str = "one_write";
/// The code of a call made again that differs from its row (8.8).
pub const CODE_REPLAY_DIVERGED: &str = "replay_diverged";

/// The declaration of a library's `clax` operations, `src/library.d.ts`.
const LIBRARY_SURFACE: &str = include_str!("library.d.ts");

static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    clax_surface::parse(LIBRARY_SURFACE, Author::Clax, &Limits::default())
        .unwrap_or_else(|e| panic!("crates/clax-pack-run/src/library.d.ts: {e}"))
});

/// The declaration of a library's five `db` operations (section 8.5,
/// `src/library.d.ts`), read once under the surface crate's default
/// limits: what an inner call's arguments are checked against.
#[must_use]
pub fn library_definition() -> &'static Definition {
    &DEFINITION
}

/// Whether the run may call the pack now (section 8.5, check 4): the
/// hash it is pinned to is in force or serving, the person may still
/// reach the clax and, for a write, the hash may write (9.4). A run
/// answers it from its approvals; a pack's test allows all ([`AllowAll`]).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Gate: MaybeSendSync {
    /// `Ok` when the call may go on; for a `db.batch`, `write` is true.
    ///
    /// # Errors
    /// The refusal the call rejects with: `forbidden`, whose message
    /// starts `pack_data_changed` for a write the hash may not make. A
    /// [`HostError::retryable`] error is a failure to decide, not a
    /// refusal: it ends the library call `unavailable`, and no row is
    /// kept.
    async fn check(&self, write: bool) -> Result<(), HostError>;
}

/// The [`Gate`] of a pack's test: every call may go on.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowAll;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Gate for AllowAll {
    async fn check(&self, _write: bool) -> Result<(), HostError> {
        Ok(())
    }
}

/// How an inner call that reached no answer of the store ended.
enum Stop {
    /// A check or the store refused it: its row keeps the refusal, and
    /// the batch entry it names (`op`, `path`) for one of a batch.
    Refused(HostError, Option<(usize, String)>),
    /// The gate, the journal or the store failed: nothing is kept.
    Broken(HostError),
    /// A dependency's call made again differed from its rows.
    Diverged(HostError),
    /// The call's tree ran out of a limit ([`Tree::exhausted`]): nothing
    /// is kept, and the outer call ends as one that ran out.
    Exhausted(HostError),
}

impl Stop {
    fn refused(code: &str, message: impl Into<String>) -> Stop {
        Stop::Refused(HostError::new(code, message), None)
    }

    /// The stop for a store error `e`: its script code when it has one
    /// (a batch's naming its entry), the code of another refusal, and a
    /// failure for anything else.
    fn of_store(e: &CoreError) -> Stop {
        if let Some((code, message)) = script_failure(e) {
            let entry = match e {
                CoreError::InBatch { op, path, .. } => Some((*op, path.clone())),
                _ => None,
            };
            return Stop::Refused(HostError::new(code, message), entry);
        }
        match e {
            CoreError::Invalid { code, message } => Stop::refused(code, message.clone()),
            other => Stop::Broken(
                HostError::new(
                    "unavailable",
                    format!("the documents could not be reached: {other}"),
                )
                .retryable(),
            ),
        }
    }

    /// The stop for a gate's error.
    fn of_gate(e: HostError) -> Stop {
        if e.retryable {
            Stop::Broken(e)
        } else {
            Stop::Refused(e, None)
        }
    }
}

/// What the host learnt in one library call.
#[derive(Default)]
struct State {
    /// Inner calls that reached the host.
    calls: u32,
    /// Each document path this call read, with the version of its last
    /// read (`None`: read and found absent).
    reads: BTreeMap<String, Option<u64>>,
    /// Whether the call made its `db.batch`.
    wrote: bool,
    /// The divergence the call ended on.
    diverged: Option<HostError>,
    /// The failure that broke the host.
    broken: Option<HostError>,
    /// What the dependency calls used.
    below: crate::call::LibraryUsage,
    /// The messages of the dependency calls that failed `provider_error`:
    /// a library's failure, which the caller passes on as its own.
    failed_below: Vec<String>,
}

/// What a library call's dependency calls run with (section 8.10): the
/// tree's packs and sandbox, the library's level in the tree, the call's
/// clock, which a nested call shares, its seed, from which a nested
/// call's own is derived (`dependency_seed`), and what the whole tree
/// shares ([`Tree`]: whether a write landed, the outer call's limits).
#[derive(Clone, Copy)]
pub struct Nest<'a> {
    pub deps: Deps<'a>,
    pub level: &'a dyn Level,
    pub now_ms: i64,
    pub seed: u32,
    pub tree: &'a Tree,
    /// The operation tagged `@read` (its pack and its name below the
    /// surface) whose call runs at or above this level, when one does:
    /// nothing at or below it writes.
    pub(crate) read: Option<(&'a str, &'a str)>,
    /// The level's depth: 0 for the outer call.
    pub(crate) depth: u8,
}

impl<'a> Nest<'a> {
    /// The outer call of a tree: at `level`, its dependencies among
    /// `deps`, with the step's clock `now_ms`, the call's `seed`, and the
    /// tree's shared state `tree` (made for this call alone).
    #[must_use]
    pub fn new(
        deps: Deps<'a>,
        level: &'a dyn Level,
        now_ms: i64,
        seed: u32,
        tree: &'a Tree,
    ) -> Nest<'a> {
        Nest {
            deps,
            level,
            now_ms,
            seed,
            tree,
            read: None,
            depth: 0,
        }
    }
}

/// The seed of the dependency's call a library call seeded with `caller`
/// makes as its inner call `i` (sections 8.9, 8.10): [`crate::seed_of`]
/// the text `<caller>.<i>`, both in decimal. A call's seed is so a
/// function of its place in the journal alone, the same for every
/// attempt, and two invocations of one tree draw different sequences.
fn dependency_seed(caller: u32, i: u8) -> u32 {
    crate::seed_of(&format!("{caller}.{i}"))
}

/// The tree of a host made alone ([`LibraryHost::new`]), or the one its
/// call shares.
enum TreeOf<'a> {
    Own(Box<Tree>),
    Shared(&'a Tree),
}

/// The host of one library call: the pack's `needs`, its documents, the
/// journal of its inner calls and its gate (the module documentation),
/// and what its dependency calls run with.
/// Made fresh for each call.
pub struct LibraryHost<'a> {
    pack: &'a ValidPack,
    docs: &'a dyn LibraryDocs,
    journal: &'a dyn InnerJournal,
    gate: &'a dyn Gate,
    nest: Option<Nest<'a>>,
    tree: TreeOf<'a>,
    state: Mutex<State>,
}

impl<'a> LibraryHost<'a> {
    /// The host of a call that has no dependencies to call, its tree its
    /// own, under the sandbox's default limits.
    #[must_use]
    pub fn new(
        pack: &'a ValidPack,
        docs: &'a dyn LibraryDocs,
        journal: &'a dyn InnerJournal,
        gate: &'a dyn Gate,
    ) -> LibraryHost<'a> {
        LibraryHost {
            pack,
            docs,
            journal,
            gate,
            nest: None,
            tree: TreeOf::Own(Box::new(Tree::new(LibraryLimits::default()))),
            state: Mutex::new(State::default()),
        }
    }

    /// The host of a call of `pack` at `nest.level` of a call tree, whose
    /// dependency calls run below it (section 8.10).
    #[must_use]
    pub fn nested(pack: &'a ValidPack, nest: Nest<'a>) -> LibraryHost<'a> {
        LibraryHost {
            pack,
            docs: nest.level.docs(),
            journal: nest.level.journal(),
            gate: nest.level.gate(),
            nest: Some(nest),
            tree: TreeOf::Shared(nest.tree),
            state: Mutex::new(State::default()),
        }
    }

    /// What the call's tree shares.
    fn tree(&self) -> &Tree {
        match &self.tree {
            TreeOf::Own(t) => t,
            TreeOf::Shared(t) => t,
        }
    }

    /// The refusal of a write while a call of an operation tagged `@read`
    /// runs at or above this library (section 8.10), naming `what` it was.
    fn read_refusal(&self, what: &str) -> Option<Stop> {
        let (pack, op) = self.nest?.read?;
        Some(Stop::refused(
            "forbidden",
            format!(
                "{what} writes, and {pack}.{op}, tagged @read, is running: nothing a read calls writes"
            ),
        ))
    }

    /// Whether the gate is still asked: until a write of the call's tree
    /// landed.
    fn gated(&self) -> bool {
        !self.tree().landed()
    }

    /// The dependency and the operation below its surface `op` names,
    /// when `op` (`<dep>.<operation>`) is one this pack's `needs.packs`
    /// declares.
    fn dependency_op<'o>(&self, op: &'o str) -> Option<(&'o str, &'o str)> {
        let (dep, name) = op.split_once('.')?;
        self.pack
            .manifest
            .packs
            .get(dep)
            .filter(|ops| ops.iter().any(|o| o == name))
            .map(|_| (dep, name))
    }

    /// Whether the dependency operation `op` writes: any but one tagged
    /// `@read` (section 8.10).
    fn dependency_writes(&self, op: &str) -> bool {
        let Some((dep, _)) = self.dependency_op(op) else {
            return false;
        };
        let Some(nest) = self.nest else { return true };
        nest.deps
            .packs
            .iter()
            .find(|p| p.name == dep)
            .and_then(|p| p.surface.operation(op))
            .is_none_or(|o| o.op.access != clax_surface::Access::Read)
    }

    /// Checks and performs inner call `i`, `op` of a dependency on `args`
    /// (section 8.10): its arguments against the dependency's surface,
    /// one write, the depth, then the dependency's library invoked on the
    /// same service, one level below.
    async fn call_dependency(&self, i: u8, op: &str, list: &[Value]) -> Result<Value, Stop> {
        let writes = self.dependency_writes(op);
        let earlier_write = writes && std::mem::replace(&mut self.state().wrote, true);
        let Some(((_, name), nest)) = self.dependency_op(op).zip(self.nest) else {
            return Err(Stop::refused(
                "unknown_op",
                format!("clax.{op}: a call of another pack's library is not answered here"),
            ));
        };
        let dep = op.split_once('.').map_or("", |(d, _)| d);
        let Some(pack) = nest.deps.packs.iter().find(|p| p.name == dep) else {
            return Err(Stop::Broken(
                HostError::new(
                    "unavailable",
                    format!("the pack {dep} this library depends on could not be read"),
                )
                .retryable(),
            ));
        };
        let Some(operation) = pack.surface.operation(op) else {
            return Err(Stop::refused(
                "unknown_op",
                format!("clax.{op} is no operation of the pack {dep}"),
            ));
        };
        let checked = operation
            .check_args(list)
            .map_err(|e| Stop::refused(clax_bot_sandbox::CODE_INVALID_ARGS, e.message))?;
        if earlier_write {
            return Err(Stop::refused(
                CODE_ONE_WRITE,
                format!(
                    "a library call makes at most one write, and this call made one: clax.{op} writes, as a db.batch does"
                ),
            ));
        }
        if writes && let Some(refusal) = self.read_refusal(&format!("clax.{op}")) {
            return Err(refusal);
        }
        // The caller's gate, as a write for an operation that writes, until
        // a write of the tree landed, and not in a call an earlier attempt
        // began.
        if self.gated() && !self.tree().begun() {
            self.gate.check(writes).await.map_err(Stop::of_gate)?;
        }
        let below = match nest.level.below(i, pack).await {
            Err(e) => return Err(Stop::Broken(e)),
            Ok(None) => {
                return Err(Stop::refused(
                    crate::settle::CODE_PROVIDER_ERROR,
                    format!(
                        "clax.{op}: a chain of calls between packs is at most 4 deep, and this one would be deeper"
                    ),
                ));
            }
            Ok(Some(below)) => below,
        };
        // The tree's limits: the CPU it has left.
        let tree = nest.tree;
        let Some(cpu_ms) = tree.cpu_left_ms() else {
            let message = format!(
                "the library call and those of its dependencies used their {} ms of CPU",
                tree.limits().0.cpu_ms
            );
            tree.exhaust(ErrorKind::CpuLimit, message.clone());
            return Err(Stop::Exhausted(HostError::new(
                crate::settle::CODE_PROVIDER_ERROR,
                message,
            )));
        };
        let mut limits = tree.limits();
        limits.0.cpu_ms = cpu_ms;
        let seed = dependency_seed(nest.seed, i);
        let call = LibraryCall {
            pack,
            op: name,
            args: checked,
            now_ms: nest.now_ms,
            seed,
            limits,
        };
        let inner = Nest {
            level: &*below,
            depth: nest.depth + 1,
            seed,
            ..nest
        };
        let out = Box::pin(call_library_at(&call, inner)).await;
        {
            let mut st = self.state();
            st.below.cpu_us += out.usage.cpu_us;
            st.below.busy_us += out.usage.busy_us;
            st.below.mem_peak_bytes = st.below.mem_peak_bytes.max(out.usage.mem_peak_bytes);
            st.below.memory_bytes = st.below.memory_bytes.max(out.usage.memory_bytes);
        }
        match out.end {
            LibraryEnd::Diverged => Err(Stop::Diverged(out.settled.err().unwrap_or_else(|| {
                HostError::new(CODE_REPLAY_DIVERGED, "a dependency's call diverged")
            }))),
            // The tree ran out: the call it ran out in ended as one that
            // runs out does, and so does every call above it.
            LibraryEnd::OutOfCompute(_) => {
                Err(Stop::Exhausted(out.settled.err().unwrap_or_else(|| {
                    HostError::new(
                        crate::settle::CODE_PROVIDER_ERROR,
                        "a dependency's call ran out",
                    )
                })))
            }
            LibraryEnd::Interrupted | LibraryEnd::Unavailable | LibraryEnd::Cancelled => {
                let message = out.settled.err().map_or_else(
                    || "the dependency's call stopped".to_string(),
                    |e| e.message,
                );
                Err(Stop::Broken(
                    HostError::new("unavailable", message).retryable(),
                ))
            }
            _ => out.settled.map_err(|e| {
                if e.code == crate::settle::CODE_PROVIDER_ERROR {
                    self.state().failed_below.push(e.message.clone());
                }
                Stop::Refused(e, None)
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The `replay_diverged` error the call ended on, when an inner call
    /// differed from its row.
    #[must_use]
    pub fn diverged(&self) -> Option<HostError> {
        self.state().diverged.clone()
    }

    /// The failure of the gate, the journal or the store that broke the
    /// host, when one did.
    #[must_use]
    pub fn broken(&self) -> Option<HostError> {
        self.state().broken.clone()
    }

    /// Whether the call made its one `db.batch`, answered or refused.
    #[must_use]
    pub fn wrote(&self) -> bool {
        self.state().wrote
    }

    /// Whether a batch of the call's tree reached the store and was not
    /// refused, in this attempt or an earlier one whose row answered it
    /// (or a row says a
    /// write may have): from then on, a failure of the gate, the journal
    /// or the store leaves the call's outcome unknown.
    #[must_use]
    pub fn landed(&self) -> bool {
        self.tree().landed()
    }

    /// The limit the call's tree ran out of, and why.
    #[must_use]
    pub fn exhausted(&self) -> Option<(ErrorKind, String)> {
        self.tree().exhausted()
    }

    /// The messages of the dependency calls that failed `provider_error`.
    #[must_use]
    pub fn failed_below(&self) -> Vec<String> {
        self.state().failed_below.clone()
    }

    /// What the call's dependency calls used, together.
    #[must_use]
    pub fn usage_below(&self) -> crate::call::LibraryUsage {
        self.state().below
    }

    /// How many inner calls reached the host.
    #[must_use]
    pub fn calls(&self) -> u32 {
        self.state().calls
    }

    /// Notes the documents an answer of `op` to `args` read.
    fn note_reads(&self, op: &str, args: &Value, answer: &Value) {
        let collection = args.get(0).and_then(Value::as_str).unwrap_or_default();
        let version = |d: &Value| d.get("version").and_then(Value::as_u64);
        let id = |d: &Value| {
            d.get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let mut st = self.state();
        match op {
            "db.get" => {
                let id = args.get(1).and_then(Value::as_str).unwrap_or_default();
                st.reads
                    .insert(format!("{collection}/{id}"), version(answer));
            }
            "db.list" | "db.query" => {
                let docs = if op == "db.list" {
                    answer.get("docs")
                } else {
                    Some(answer)
                };
                for d in docs.and_then(Value::as_array).into_iter().flatten() {
                    st.reads
                        .insert(format!("{collection}/{}", id(d)), version(d));
                }
            }
            _ => {}
        }
    }

    /// Checks and performs inner call `i`, `op` on `args` (whose hash is
    /// `hash`), which has no row.
    async fn perform(&self, i: u8, op: &str, args: &Value, hash: &str) -> Result<Value, Stop> {
        let list = args.as_array().map_or(&[][..], Vec::as_slice);
        if !op.starts_with("db.") && self.dependency_op(op).is_some() {
            return self.call_dependency(i, op, list).await;
        }
        // Every db.batch that reaches the host is the call's one write,
        // whatever its outcome, a refusal of its arguments included.
        let earlier_write = op == "db.batch" && std::mem::replace(&mut self.state().wrote, true);
        // 1. The arguments.
        let Some(operation) = library_definition().operation(op) else {
            return Err(Stop::refused(
                "unknown_op",
                format!("clax.{op} is no operation of a library's clax"),
            ));
        };
        let checked = operation
            .check_args(list)
            .map_err(|e| Stop::refused(clax_bot_sandbox::CODE_INVALID_ARGS, e.message))?;
        if op == "db.batch" {
            // An `Int` may be negative; a version may not.
            let entries = checked.first().and_then(Value::as_array);
            for (k, w) in entries.into_iter().flatten().enumerate() {
                if w.get("if_version").is_some_and(|v| v.as_u64().is_none()) {
                    return Err(Stop::refused(
                        clax_bot_sandbox::CODE_INVALID_ARGS,
                        format!(
                            "clax.db.batch: argument 1 (writes)[{k}].if_version must be a version, a whole number from 0"
                        ),
                    ));
                }
            }
        }
        if op == "db.list" {
            // An `Int` may be negative; a page's size may not.
            let limit = checked.get(1).and_then(|o| o.get("limit"));
            if limit.is_some_and(|l| !l.is_null() && l.as_u64().is_none()) {
                return Err(Stop::refused(
                    clax_bot_sandbox::CODE_INVALID_ARGS,
                    "clax.db.list: argument 2 (opts).limit must be a whole number from 0",
                ));
            }
        }
        let rules = self.docs.rules();
        let collection = checked
            .first()
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let outside = |c: &str, side: &str| {
            if private(c, rules) {
                format!(
                    "the collection `{c}` is private to each viewer (under `data/users` or a `{{self}}` rule of the clax), and no pack reaches it"
                )
            } else {
                format!(
                    "the collection `{c}` is outside the pack's needs: no pattern of `{}`'s needs.db.{side} covers it",
                    self.pack.name
                )
            }
        };
        if op == "db.batch" {
            // 2. One write.
            if earlier_write {
                return Err(Stop::refused(
                    CODE_ONE_WRITE,
                    "a library call makes at most one db.batch, and this call made one: put every write in that one batch",
                ));
            }
            if let Some(refusal) = self.read_refusal("clax.db.batch") {
                return Err(refusal);
            }
            let entries = checked
                .first()
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let path_of = |w: &Value| {
                let s = |k: &str| w.get(k).and_then(Value::as_str).unwrap_or_default();
                format!("{}/{}", s("collection"), s("id"))
            };
            // 3. Needs: the collection of each entry's document, which an
            // ID holding `/` would move.
            for (k, w) in entries.iter().enumerate() {
                let path = path_of(w);
                let c = path.rsplit_once('/').map_or("", |(c, _)| c);
                if !covered(&self.pack.manifest.write, c, rules) {
                    return Err(Stop::Refused(
                        HostError::new(
                            "forbidden",
                            format!("batch write {k} ({path}): {}", outside(c, "write")),
                        ),
                        Some((k, path)),
                    ));
                }
            }
            // 5. Pins.
            for (k, w) in entries.iter().enumerate() {
                let path = path_of(w);
                if let Some(why) = self.pin_refusal(w, &path) {
                    return Err(Stop::Refused(
                        HostError::new("invalid", format!("batch write {k} ({path}): {why}")),
                        Some((k, path)),
                    ));
                }
            }
            // 4 and 6. The gate, inside the write, and the store: the
            // documents answer a batch made again before either.
            let writes = batch_writes(&checked).map_err(|e| Stop::of_store(&e))?;
            let call = InnerWrite {
                index: i,
                op: op.to_string(),
                args_hash: hash.to_string(),
                op_id: self.journal.op_id(i, op, hash),
            };
            // Once a write of the tree landed, no gate is asked. The tree
            // lands as the batch is sent, an answer lost included; a
            // refusal (the gate's, a conflict, the store's) wrote nothing,
            // and puts back what was. A failure breaks the host, and the
            // tree stays landed.
            let gate: &dyn Gate = if self.gated() { self.gate } else { &AllowAll };
            let was = self.tree().landed();
            self.tree().land();
            let written =
                self.docs
                    .batch(&call, writes.clone(), gate)
                    .await
                    .map_err(|e| match e {
                        WriteFailed::Refused(e) => {
                            let stop = Stop::of_store(&e);
                            if matches!(stop, Stop::Refused(..)) {
                                self.tree().unland_to(was);
                            }
                            stop
                        }
                        WriteFailed::Unknown(e) => Stop::Broken(HostError::new(
                            "unavailable",
                            format!("the batch may have been written and its outcome was not recorded: {e}"),
                        )),
                        WriteFailed::Diverged(e) => Stop::Diverged(HostError::new(
                            CODE_REPLAY_DIVERGED,
                            format!(
                                "inner call {i} of this library call is a batch with other arguments than the one the store holds from when it was first made: the call took another path when run again ({e})"
                            ),
                        )),
                    })?;
            return Ok(batch_answer(&writes, &written));
        }
        // 3. Needs, for a read: its collection, or a document's.
        let read_collection = match op {
            "db.get" => {
                let id = checked.get(1).and_then(Value::as_str).unwrap_or_default();
                let path = format!("{collection}/{id}");
                path.rsplit_once('/')
                    .map_or(String::new(), |(c, _)| c.to_string())
            }
            _ => collection.clone(),
        };
        if op != "db.collections" && !covered(&self.pack.manifest.read, &read_collection, rules) {
            return Err(Stop::refused(
                "forbidden",
                outside(&read_collection, "read"),
            ));
        }
        // 4. The gate, until a write of the call's tree landed: once one
        // has, the tree is finished as it began, and nothing refuses it
        // for a withdrawal that came after its write.
        if self.gated() {
            self.gate.check(false).await.map_err(Stop::of_gate)?;
        }
        // 6. The store.
        let store = |e: CoreError| Stop::of_store(&e);
        match op {
            "db.collections" => {
                let names = self.docs.collections().await.map_err(store)?;
                let reach = |c: &str| {
                    covered(&self.pack.manifest.read, c, rules)
                        || covered(&self.pack.manifest.write, c, rules)
                };
                Ok(json!(
                    names.into_iter().filter(|c| reach(c)).collect::<Vec<_>>()
                ))
            }
            "db.get" => {
                let id = checked.get(1).and_then(Value::as_str).unwrap_or_default();
                let doc = self.docs.get(&collection, id).await.map_err(store)?;
                Ok(doc.as_ref().map_or(Value::Null, doc_json))
            }
            "db.list" => {
                let opts = checked.get(1).cloned().unwrap_or(Value::Null);
                let limit = opts
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
                let cursor = opts
                    .get("cursor")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let page = self
                    .docs
                    .list(&collection, limit, cursor)
                    .await
                    .map_err(store)?;
                let docs: Vec<Value> = page.docs.iter().map(doc_json).collect();
                Ok(json!({"docs": docs, "next_cursor": page.next_cursor}))
            }
            _ => {
                let q = checked.get(1).and_then(Value::as_object);
                let triples: Vec<Value> = q
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| json!([k, "==", v]))
                    .collect();
                let filters = parse_where(&Value::Array(triples)).map_err(store)?;
                // Every match, page by page, under the store's bound on an
                // unlimited query.
                let (mut docs, mut bytes, mut cursor) = (Vec::new(), 0usize, None);
                loop {
                    let page = self
                        .docs
                        .query(&collection, filters.clone(), cursor)
                        .await
                        .map_err(store)?;
                    for d in &page.docs {
                        bytes += d.data.to_string().len();
                        if bytes > MAX_UNLIMITED_QUERY_BYTES {
                            return Err(Stop::refused(
                                "too_large",
                                format!(
                                    "clax.db.query: the documents matching hold more than the {MAX_UNLIMITED_QUERY_BYTES} bytes a query answers; narrow the query, or read the collection page by page with db.list"
                                ),
                            ));
                        }
                        docs.push(doc_json(d));
                    }
                    match page.next_cursor {
                        Some(next) => cursor = Some(next),
                        None => break,
                    }
                }
                Ok(Value::Array(docs))
            }
        }
    }

    /// Why the batch entry `w`, on the document at `path`, breaks the
    /// pinning rule of 8.6, if it does.
    fn pin_refusal(&self, w: &Value, path: &str) -> Option<String> {
        let op = w.get("op").and_then(Value::as_str).unwrap_or_default();
        let pin = w.get("if_version").and_then(Value::as_u64);
        let read = self.state().reads.get(path).copied();
        match (read, op, pin) {
            (Some(Some(v)), _, Some(p)) if p == v => None,
            (Some(Some(v)), _, _) => Some(format!(
                "this call read it at version {v}; pin if_version to {v}"
            )),
            (Some(None), "set", None) => None,
            (Some(None), "set", Some(_)) => Some(
                "this call read it and found no document: a set of it carries no if_version"
                    .to_string(),
            ),
            (Some(None), _, _) => Some(format!(
                "this call read it and found no document: there is no version to {op}"
            )),
            (None, "set", None) => None,
            (None, "set", Some(_)) => Some(
                "this call did not read it: a set of a document the call did not read carries no if_version, and creates it"
                    .to_string(),
            ),
            (None, _, Some(_)) => None,
            (None, _, None) => Some(format!(
                "{} pins if_version to the version read; read the document first",
                if op == "update" { "an update" } else { "a delete" }
            )),
        }
    }
}

/// A document as a library's `db` answers it: `{id, version, data}`.
fn doc_json(d: &Doc) -> Value {
    json!({"id": d.id, "version": d.version, "data": d.data})
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Host for LibraryHost<'_> {
    async fn call(&self, op: &str, args: Value) -> Result<Value, HostError> {
        let i = {
            let mut st = self.state();
            if let Some(e) = st.diverged.clone().or_else(|| st.broken.clone()) {
                return Err(e);
            }
            st.calls += 1;
            st.calls
        };
        // The tree's one call limit, at every level.
        if let Err((_, message)) = self.tree().count_call() {
            return Err(HostError::new(crate::settle::CODE_PROVIDER_ERROR, message));
        }
        let Some(i) = u8::try_from(i).ok().filter(|_| i <= MAX_INNER_CALLS) else {
            return Err(HostError::new(
                "call_limit",
                format!("a library call makes at most {MAX_INNER_CALLS} inner calls"),
            ));
        };
        let hash = args_hash(&args);
        self.journal.saw(i, op, &args);
        let broken = |e: HostError| {
            let e = HostError::new("unavailable", e.message).retryable();
            self.state().broken = Some(e.clone());
            e
        };
        match self.journal.row(i).await {
            Err(e) => return Err(broken(e)),
            Ok(Some(row)) => {
                if row.op != op || row.args_hash != hash {
                    let e = HostError::new(
                        CODE_REPLAY_DIVERGED,
                        format!(
                            "inner call {i} of this library call was clax.{} when it was first made, with other arguments or another operation than clax.{op} now: the library is not deterministic",
                            row.op
                        ),
                    );
                    self.state().diverged = Some(e.clone());
                    return Err(e);
                }
                if op == "db.batch" {
                    self.state().wrote = true;
                    if row.ok {
                        self.tree().land();
                    }
                } else if self.dependency_op(op).is_some() && self.dependency_writes(op) {
                    // Whatever a dependency that writes answered, it may
                    // have written below; one tagged `@read` did not.
                    self.state().wrote = true;
                    self.tree().land();
                }
                let out = row.outcome();
                if let Ok(v) = &out {
                    self.note_reads(op, &args, v);
                }
                return out;
            }
            Ok(None) => {}
        }
        let (outcome, row) = match self.perform(i, op, &args, &hash).await {
            Ok(v) => (
                Ok(v.clone()),
                InnerRow {
                    op: op.to_string(),
                    args_hash: hash,
                    ok: true,
                    result: v,
                },
            ),
            Err(Stop::Broken(e)) => return Err(broken(e)),
            Err(Stop::Diverged(e)) => {
                self.state().diverged = Some(e.clone());
                return Err(e);
            }
            Err(Stop::Exhausted(e)) => return Err(e),
            Err(Stop::Refused(e, entry)) => {
                let mut result = json!({"code": e.code, "message": e.message});
                if let Some((k, path)) = entry {
                    result["op"] = json!(k);
                    result["path"] = json!(path);
                }
                (
                    Err(e),
                    InnerRow {
                        op: op.to_string(),
                        args_hash: hash,
                        ok: false,
                        result,
                    },
                )
            }
        };
        self.journal.keep(i, &row).await.map_err(broken)?;
        if let Ok(v) = &outcome {
            self.note_reads(op, &args, v);
        }
        outcome
    }
}
