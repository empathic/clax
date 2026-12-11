//! One library call, start to end (the Pack API reference, sections 8.4,
//! 8.8 and 8.9).

use crate::deps::{Deps, Flat, Tree, service_spec};
use crate::docs::LibraryDocs;
use crate::host::{Gate, LibraryHost, Nest};
use crate::journal::{InnerJournal, MAX_INNER_CALLS};
use crate::settle::{CODE_PROVIDER_ERROR, HostEnd, cut, settle};
use clax_bot_sandbox::{
    CallRecord, CancelToken, Determinism, ErrorKind, HostError, Invocation, Limits, Sandbox,
};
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
    /// The memory peak its service sampled, in bytes: the service's, which
    /// every library of the clax shares.
    pub mem_peak_bytes: u64,
    /// The memory limit of its service, in bytes: billed when it is over
    /// the peak.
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
    /// time of every invocation of its tree, and its service's memory
    /// (section 8.10).
    pub usage: LibraryUsage,
    /// Whether a batch of the call, or of a dependency call below it,
    /// reached the store (or a row says one may have): whatever it
    /// answered, a write may have landed (section 8.10).
    pub landed: bool,
}

/// Runs one call of a pack's library (section 8) in a library service of
/// its own, which `sandbox` makes of `call.pack` alone
/// ([`service_spec`]) and which ends with the call: operation `call.op`
/// of the pack's module on `call.args`, its `clax` the five `db`
/// operations and `clax.error`, its clock frozen at `call.now_ms` and
/// `Math.random` seeded with `call.seed`, under `call.limits`; each inner
/// call checked and answered by a [`LibraryHost`] over `docs`, `journal`
/// and `gate`; and the run settled as section 8.8 says. A caller that
/// makes several calls holds one service across them instead
/// ([`call_library_at`] over [`Deps::service`]).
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
    let service = sandbox.serve(service_spec(std::slice::from_ref(call.pack), call.limits));
    let level = Flat {
        journal,
        docs,
        gate,
    };
    let tree = Tree::new(call.limits);
    let deps = Deps {
        packs: &packs,
        service: &*service,
        cancel,
    };
    call_library_at(call, Nest::new(deps, &level, call.now_ms, call.seed, &tree)).await
}

/// [`call_library`] at a level of a call tree (section 8.10), invoked on
/// `nest.deps.service`, the clax's one library service: the library's
/// journal, documents and gate are `nest.level`'s, and its
/// `clax.<dep>.<op>` calls, for each operation its `needs.packs`
/// declares, are answered by the dependency's library in the same
/// service one level below, among `nest.deps.packs`, the whole tree under
/// the limits of `nest.tree` (the outer call's: `call.limits` for the
/// outer call, made with [`Nest::new`] over a [`Tree`] of those limits).
/// What the dependency calls use is added to the call's usage, and the
/// outer call's logs are the tree's.
pub async fn call_library_at<'a>(call: &'a LibraryCall<'a>, nest: Nest<'a>) -> LibraryOutcome {
    let (service, cancel) = (nest.deps.service, nest.deps.cancel);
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
    if pack
        .library
        .as_ref()
        .and_then(|l| l.local(call.op))
        .is_none()
    {
        return unrun(format!(
            "{}.{} is no operation the pack's library answers",
            pack.name, call.op
        ));
    }
    let invocation = Invocation {
        pack: pack.name.clone(),
        op: call.op.to_string(),
        args: Value::Array(call.args.clone()),
        determinism: Determinism {
            now_ms: call.now_ms,
            seed: call.seed,
        },
    };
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
    let outcome = service
        .invoke(&invocation, &host, &call.limits.0, cancel)
        .await;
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
    // A call of the tree that ran out ends the whole tree so.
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
            // Every call of the tree ran in the one service.
            mem_peak_bytes: outcome.mem_peak_bytes.max(below.mem_peak_bytes),
            memory_bytes: call.limits.0.memory_bytes,
            wall_us: outcome.wall_us,
        },
        logs,
        calls: outcome.calls,
        landed,
    }
}
