//! One library call, start to end (the Pack API reference, sections 8.4,
//! 8.8 and 8.9).

use crate::deps::{Deps, Flat, Tree, chain_levels};
use crate::docs::LibraryDocs;
use crate::host::{Gate, LIBRARY_OPS, LibraryHost, Nest};
use crate::journal::{InnerJournal, MAX_INNER_CALLS, PLACE_LEVELS};
use crate::settle::{CODE_PROVIDER_ERROR, HostEnd, cut, settle};
use clax_bot_sandbox::{CallRecord, CancelToken, ErrorKind, HostError, Limits, Sandbox, Script};
use clax_pack::ValidPack;
use serde_json::Value;

/// What a library call runs under (section 8.9): the sandbox's
/// [`Limits`], the environment's library limits, apart from the model
/// script's. The default is the sandbox's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LibraryLimits(pub Limits);

impl LibraryLimits {
    /// Whether a library call can run under these limits: the sandbox's
    /// own rule ([`Limits::validate`]), and at most
    /// [`MAX_INNER_CALLS`] (255) host calls, since an inner call's index
    /// is one byte of its journal place
    /// ([`inner_seq`](crate::inner_seq)).
    ///
    /// # Errors
    /// What is wrong with them.
    pub fn validate(&self) -> Result<(), String> {
        self.0.validate()?;
        if self.0.max_calls > MAX_INNER_CALLS {
            return Err(format!(
                "max_calls is {}; a library call makes at most {MAX_INNER_CALLS}",
                self.0.max_calls
            ));
        }
        Ok(())
    }
}

/// One call of a pack's library operation.
#[derive(Clone, Debug)]
pub struct LibraryCall<'a> {
    pub pack: &'a ValidPack,
    /// The operation's name below the surface: `move`, `columns.list`.
    pub op: &'a str,
    /// Its arguments as `Operation::check_args` gave them back: one for
    /// each parameter, `null` for one left out.
    pub args: Vec<Value>,
    /// The frozen clock: the step's, `0` in a test.
    pub now_ms: i64,
    /// `Math.random`'s seed ([`seed_of`](crate::seed_of)), `0` in a test.
    pub seed: u32,
    pub limits: LibraryLimits,
}

/// How a library call ended, beside what it settled as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryEnd {
    /// The library returned (a value, or one the result type or the
    /// result limit refuses).
    Returned,
    /// The library threw, a host error or anything else, or did not
    /// compile.
    Threw,
    /// The library was not run, or its script was refused for what the
    /// host gave it: no such library operation, limits or operations the
    /// sandbox refuses.
    Refused,
    /// The library ran out of CPU, memory or calls (the
    /// [`ErrorKind`]).
    OutOfCompute(ErrorKind),
    /// The sandbox could take no script, or the gate, the journal or the
    /// store failed before the call's batch reached the store: nothing was
    /// written, and the call may succeed made again (`unavailable`,
    /// retryable).
    Unavailable,
    /// The gate, the journal or the store failed after the call's batch
    /// reached the store (whatever the store answered, or with no answer,
    /// or answered from a row of an earlier attempt): the call's outcome
    /// is not known to be recorded. A driver runs the same call again over
    /// the same journal and place, which is safe because the batch is
    /// under its operation ID, and hands the script no answer before
    /// that. [`LibraryOutcome::settled`] is `unknown_outcome`, not
    /// retryable, for a driver that cannot: Clax's code for a write whose
    /// outcome is unknown.
    Interrupted,
    /// An inner call differed from the one journaled at its place.
    Diverged,
    /// The call's cancel token was cancelled.
    Cancelled,
}

/// What a library call used, for its own compute line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LibraryUsage {
    /// CPU the engine measured, in microseconds: what is billed.
    pub cpu_us: u64,
    /// Wall time the engine was busy, in microseconds.
    pub busy_us: u64,
    /// The memory peak the sandbox sampled, in bytes.
    pub mem_peak_bytes: u64,
    /// The memory limit the call ran under, in bytes: billed when it is
    /// over the peak.
    pub memory_bytes: u64,
    /// Wall time of the whole call, inner calls included, in
    /// microseconds.
    pub wall_us: u64,
}

/// A library call's outcome: what the model's call settles as, how the
/// library ended, its `console.log` lines, its inner calls and its
/// usage.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryOutcome {
    /// The value, or the error the model's call rejects with (section
    /// 8.8), its message at most 4 KiB.
    pub settled: Result<Value, HostError>,
    pub end: LibraryEnd,
    pub logs: Vec<String>,
    /// The inner calls the library made, in order, as the sandbox
    /// recorded them.
    pub calls: Vec<CallRecord>,
    /// What it used, its dependencies' calls included: the CPU and busy
    /// time of every sandbox of its tree, and the memory of its deepest
    /// chain (section 8.10).
    pub usage: LibraryUsage,
    /// Whether a batch of the call, or of a dependency call below it,
    /// reached the store (or a row says one may have): whatever it
    /// answered, a write may have landed (section 8.10).
    pub landed: bool,
}

/// Runs one call of a pack's library in a fresh sandbox (section 8):
/// the body of section 8.4 for `call.op` and `call.args`, titled
/// `<pack>/lib.js`, whose `clax` holds the five `db` operations and
/// `clax.error`, its clock frozen at `call.now_ms` and `Math.random`
/// seeded with `call.seed`, on `sandbox` under `call.limits`; each inner
/// call checked and answered by a [`LibraryHost`] over `docs`, `journal`
/// and `gate`; and the run settled as section 8.8 says.
///
/// It never fails: a call it cannot run (no such library operation,
/// limits [`LibraryLimits::validate`] refuses) settles `provider_error`,
/// [`LibraryEnd::Refused`]. A run implements `docs`, `journal` and `gate`
/// over its person's documents, its call journal (rows at
/// [`inner_seq`](crate::inner_seq)`(outer_seq, &[i])`, batches under the
/// operation ID of that place) and its approvals; a pack's test over a
/// [`ScratchDocs`](crate::ScratchDocs), a
/// [`MemoryJournal`](crate::MemoryJournal) and [`AllowAll`](crate::AllowAll).
pub async fn call_library(
    sandbox: &dyn Sandbox,
    call: &LibraryCall<'_>,
    docs: &dyn LibraryDocs,
    journal: &dyn InnerJournal,
    gate: &dyn Gate,
    cancel: &CancelToken,
) -> LibraryOutcome {
    let packs: [ValidPack; 0] = [];
    let level = Flat {
        journal,
        docs,
        gate,
    };
    let tree = Tree::new(call.limits);
    let deps = Deps {
        packs: &packs,
        sandbox,
        cancel,
    };
    call_library_at(call, Nest::new(deps, &level, call.now_ms, call.seed, &tree)).await
}

/// How many libraries `pack`'s library, called at `nest`'s level, may
/// start one inside another below it: its dependencies' longest chain
/// among `nest.deps.packs` ([`chain_levels`] less its own), within the
/// levels the places have left below this one. The outermost call of a
/// tree (a pack's case, alone in its sandbox) reserves its chain by it;
/// a nested call runs in its chain's room whatever it says.
fn nests_below(pack: &ValidPack, nest: &Nest<'_>) -> u8 {
    let left = u8::try_from(PLACE_LEVELS)
        .unwrap_or(u8::MAX)
        .saturating_sub(1)
        .saturating_sub(nest.depth);
    chain_levels(&pack.name, nest.deps.packs)
        .saturating_sub(1)
        .min(left)
}

/// [`call_library`] at a level of a call tree (section 8.10): the
/// library's journal, documents and gate are `nest.level`'s, and its
/// `clax.<dep>.<op>` calls, for each operation its `needs.packs`
/// declares, are answered by the dependency's library one level below,
/// among `nest.deps.packs`, the whole tree under the limits of
/// `nest.tree` (the outer call's: `call.limits` for the outer call, made
/// with [`Nest::new`] over a [`Tree`] of those limits). What the
/// dependency calls use is added to the call's usage, and the outer
/// call's logs are the tree's.
pub async fn call_library_at<'a>(call: &'a LibraryCall<'a>, nest: Nest<'a>) -> LibraryOutcome {
    let (sandbox, cancel) = (nest.deps.sandbox, nest.deps.cancel);
    let pack = call.pack;
    let unrun = |why: String| LibraryOutcome {
        settled: Err(HostError::new(CODE_PROVIDER_ERROR, cut(&why))),
        end: LibraryEnd::Refused,
        logs: Vec::new(),
        calls: Vec::new(),
        usage: LibraryUsage {
            memory_bytes: call.limits.0.memory_bytes,
            ..LibraryUsage::default()
        },
        landed: false,
    };
    if let Err(e) = call.limits.validate() {
        return unrun(format!(
            "{}.{} was not run: the library limits are not usable: {e}",
            pack.name, call.op
        ));
    }
    let Some(body) = pack.library_body(call.op, &call.args) else {
        return unrun(format!(
            "{}.{} is no operation the pack's library answers",
            pack.name, call.op
        ));
    };
    let script = Script::new(format!("{}/lib.js", pack.name), body)
        .with_ops(
            LIBRARY_OPS.iter().map(ToString::to_string).chain(
                pack.manifest
                    .packs
                    .iter()
                    .flat_map(|(dep, ops)| ops.iter().map(move |op| format!("{dep}.{op}"))),
            ),
        )
        .with_clax_error()
        .with_determinism(call.now_ms, call.seed)
        .with_nests(nests_below(pack, &nest))
        // A body made from a `lib.js` the validator accepted passes
        // `check_body` (the Pack API reference, 8.4): a sandbox that
        // checks a script's code before its run parses it no more.
        .with_checked_body();
    // A call of an operation tagged `@read` writes nothing, nor does
    // anything below it.
    let reads = pack
        .surface
        .operation(&format!("{}.{}", pack.name, call.op))
        .is_some_and(|o| o.op.access == clax_surface::Access::Read);
    let read = nest
        .read
        .or_else(|| reads.then_some((pack.name.as_str(), call.op)));
    let tree = nest.tree;
    let host = LibraryHost::nested(pack, Nest { read, ..nest });
    let outcome = sandbox.run(&script, &host, &call.limits.0, cancel).await;
    tree.spend_cpu(outcome.cpu_us);
    let end = HostEnd {
        diverged: host.diverged(),
        broken: host.broken(),
        landed: host.landed(),
        begun: tree.begun(),
        exhausted: host.exhausted(),
        failed_below: host.failed_below(),
    };
    let landed = host.landed();
    let below = host.usage_below();
    let (settled, end) = settle(call, &outcome, end);
    // A sandbox of the tree that ran out ends the whole tree so.
    if let (LibraryEnd::OutOfCompute(kind), Err(e)) = (end, &settled) {
        tree.exhaust(kind, e.message.clone());
    }
    let logs = if nest.depth == 0 {
        tree.all_logs(outcome.logs)
    } else {
        let at = format!("{}.{}: ", pack.name, call.op);
        tree.keep_logs(outcome.logs.iter().map(|l| format!("{at}{l}")).collect());
        outcome.logs
    };
    LibraryOutcome {
        settled,
        end,
        usage: LibraryUsage {
            cpu_us: outcome.cpu_us + below.cpu_us,
            busy_us: outcome.busy_us + below.busy_us,
            // One chain of sandboxes is alive at once: this one and the
            // deepest below it.
            mem_peak_bytes: outcome.mem_peak_bytes + below.mem_peak_bytes,
            memory_bytes: call.limits.0.memory_bytes + below.memory_bytes,
            wall_us: outcome.wall_us,
        },
        logs,
        calls: outcome.calls,
        landed,
    }
}
