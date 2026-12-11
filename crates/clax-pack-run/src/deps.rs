//! Calls of one pack's library by another's (the Pack API reference,
//! section 8.10).
//!
//! A library's `clax.<dep>.<op>(…)`, for an operation its `needs.packs`
//! declares, is a host call of the caller's invocation, checked and
//! journaled by its host, and answered by the dependency's library in the
//! same library service ([`Deps::service`]), invoked from inside that
//! host call while the caller waits: a nested library call, under the
//! same run, person and journal, with the dependency's own `needs`,
//! documents and gate. A library is never entered while one of its
//! operations runs (the validator refuses cycles, and the service ends
//! such an invocation thrown). Each
//! library of the tree has a [`Level`]: its journal (its inner calls'
//! rows), its documents and its gate; the dependency called at the
//! caller's inner call `i` has the level [`Level::below`] gives, whose
//! inner calls a run keeps at the places `inner_seq(outer, [.., i, j])`
//! (four levels at most: the place encoding is the depth bound, and
//! the validator refuses cycles). A call one level deeper than the
//! places reach is refused `provider_error`, before anything runs.
//!
//! The rules across the tree (the host, `crate::host`):
//!
//! - **One write a library.** A call of an operation that is not tagged
//!   `@read` is the calling library's one write: after it a `db.batch`
//!   or another such call rejects `one_write`, and after a `db.batch`
//!   such a call does. The dependency has its own one write; each batch
//!   is all or nothing on its own.
//! - **Journaled.** The dependency call has a row at the caller's inner
//!   place, kept once it settled; a replay finds the row and runs nothing.
//!   A replay without the row runs the dependency again over the same
//!   journal: its inner calls are answered from their rows and its batch
//!   from the store's record of its operation ID, so nothing is written
//!   twice.
//! - **Landed, once for the tree.** Once a batch anywhere in the tree
//!   reached the store and was not refused (a refusal, of the gate or
//!   the store, wrote nothing), or a row says a write of it may have (a
//!   batch's,
//!   or a call of a dependency operation not tagged `@read`), the whole
//!   tree counts as landed ([`Tree::landed`]): no level asks its gate
//!   again, and every call of the tree still running ends with its answer
//!   or interrupted, never with a refusal of the gate, and is made again
//!   over the same journal.
//! - **The caller's gate first.** Before each dependency call, while
//!   nothing in the tree has landed, the caller's gate is asked, as a
//!   write when the operation is not tagged `@read`; not in a call an
//!   earlier attempt began ([`Tree::began`]), whose dependency call may
//!   have written with its rows lost. A run's dependency checks, inside
//!   its batch's transaction, the pins of every library above it as well
//!   as its own, so a write below a withdrawn caller is refused there.
//! - **`@read` all the way down.** While a call of an operation tagged
//!   `@read` runs, nothing below it writes: a `db.batch`, or a call of a
//!   dependency operation not tagged `@read`, by it or anywhere below it
//!   in the tree, rejects `forbidden` before it reaches the store. The
//!   validator cannot refuse such a library at publish: whether a function
//!   reaches `clax.db.batch` is known only by running it (a helper shared
//!   by a read and a write, a name computed at run time), so the refusal
//!   at run time is the rule.
//! - **One budget.** The tree spends the outer call's limits together
//!   ([`Tree`]): its host calls, at every level and dependency calls
//!   included, count toward the one `max_calls`; a nested call runs under
//!   the CPU the tree has left (the outer `cpu_ms` less what the
//!   invocations of the tree that ended used), and the tree's CPU is
//!   checked again as each call ends (an invocation's CPU is known when it
//!   ends, so the live chain may use up to [`PLACE_LEVELS`] x `cpu_ms`
//!   before the outer call ends; what it used is charged); the logs of
//!   every call are kept
//!   under the one `max_log_bytes`; and a nested call's result is under
//!   the same `max_result_bytes`. Running out anywhere ends the outer call
//!   as a single library running out does: `provider_error`,
//!   [`LibraryEnd::OutOfCompute`](crate::LibraryEnd::OutOfCompute) with
//!   the limit's kind. Memory is the service's, one heap every library of
//!   the clax shares: `memory_bytes`, 64 MiB at the defaults, whatever the
//!   depth. The usage the outer call reports, and a run charges, is the
//!   tree's: the CPU and busy time of every invocation, and the service's
//!   memory.

use crate::call::LibraryLimits;
use crate::docs::LibraryDocs;
use crate::host::{AllowAll, Gate, LIBRARY_OPS};
#[cfg(doc)]
use crate::journal::PLACE_LEVELS;
use crate::journal::{InnerJournal, MemoryJournal};
use clax_bot_sandbox::{
    CancelToken, ErrorKind, HostError, MaybeSendSync, Service, ServiceModule, ServiceSpec,
};
use clax_pack::ValidPack;
use std::sync::Mutex;

/// One library's place in a call tree: the journal of its inner calls,
/// its documents and its gate, and the level of a dependency it calls.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Level: MaybeSendSync {
    fn journal(&self) -> &dyn InnerJournal;
    fn docs(&self) -> &dyn LibraryDocs;
    fn gate(&self) -> &dyn Gate;

    /// The level of the dependency `pack` that this library calls at its
    /// inner call `i`; `None` when the journal has no places that deep.
    ///
    /// # Errors
    /// What could not be read to make it (the dependency's pin, its
    /// documents): a failure, not a refusal.
    async fn below(
        &self,
        i: u8,
        pack: &ValidPack,
    ) -> Result<Option<Box<dyn Level + '_>>, HostError>;
}

/// The level of a library with no dependencies to call: its journal,
/// documents and gate, and nothing below.
pub struct Flat<'a> {
    pub journal: &'a dyn InnerJournal,
    pub docs: &'a dyn LibraryDocs,
    pub gate: &'a dyn Gate,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Level for Flat<'_> {
    fn journal(&self) -> &dyn InnerJournal {
        self.journal
    }
    fn docs(&self) -> &dyn LibraryDocs {
        self.docs
    }
    fn gate(&self) -> &dyn Gate {
        self.gate
    }
    async fn below(
        &self,
        _i: u8,
        _pack: &ValidPack,
    ) -> Result<Option<Box<dyn Level + '_>>, HostError> {
        Ok(None)
    }
}

/// A level of a call tree over one store and one [`MemoryJournal`], every
/// call allowed: a pack's test (section 7.4: a dependency answered by
/// that pack's library from the same version, on the same scratch
/// store), and the runtime's tests.
pub struct MemoryLevel<'a> {
    pub journal: MemoryJournal,
    pub docs: &'a dyn LibraryDocs,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Level for MemoryLevel<'_> {
    fn journal(&self) -> &dyn InnerJournal {
        &self.journal
    }
    fn docs(&self) -> &dyn LibraryDocs {
        self.docs
    }
    fn gate(&self) -> &dyn Gate {
        &AllowAll
    }
    async fn below(
        &self,
        i: u8,
        _pack: &ValidPack,
    ) -> Result<Option<Box<dyn Level + '_>>, HostError> {
        Ok(self.journal.nested(i).map(|journal| {
            Box::new(MemoryLevel {
                journal,
                docs: self.docs,
            }) as Box<dyn Level + '_>
        }))
    }
}

/// What a tree of library calls shares: every pack a library of it may
/// call, by name (each as its dependent's approval pinned it, or as the
/// same version of the clax carries it in a pack's test), the library
/// service every call of it is invoked on, and the run's cancel token.
#[derive(Clone, Copy)]
pub struct Deps<'a> {
    pub packs: &'a [ValidPack],
    pub service: &'a dyn Service,
    pub cancel: &'a CancelToken,
}

/// What a library service holds for `packs` (section 8.4): each pack with
/// a library as the module `packs/<name>/lib.js`
/// ([`clax_pack::service_module`]), its `clax` the five `db` operations
/// ([`LIBRARY_OPS`]) and each operation its `needs.packs` declares
/// (`<dep>.<op>`), under `limits`: the most CPU one call may be given and
/// the memory of the whole service.
#[must_use]
pub fn service_spec(packs: &[ValidPack], limits: LibraryLimits) -> ServiceSpec {
    ServiceSpec {
        modules: packs
            .iter()
            .filter_map(|pack| {
                Some(ServiceModule {
                    pack: pack.name.clone(),
                    source: pack.service_module()?,
                    ops: LIBRARY_OPS
                        .iter()
                        .map(ToString::to_string)
                        .chain(
                            pack.manifest.packs.iter().flat_map(|(dep, ops)| {
                                ops.iter().map(move |op| format!("{dep}.{op}"))
                            }),
                        )
                        .collect(),
                })
            })
            .collect(),
        limits: limits.0,
    }
}

/// What one tree of library calls shares (section 8.10, the module
/// documentation): whether a write of it landed, and the outer call's
/// limits, which every call of the tree spends together. Made once for
/// the outer call.
pub struct Tree {
    limits: LibraryLimits,
    state: Mutex<TreeState>,
}

#[derive(Default)]
struct TreeState {
    landed: bool,
    /// Whether an earlier attempt began the call ([`Tree::began`]).
    begun: bool,
    /// Host calls made, at every level.
    calls: u32,
    /// CPU used by the invocations of the tree that ended, in
    /// microseconds.
    cpu_us: u64,
    /// Whether a nested call was made: until one is, the outer call's
    /// invocation is held to the CPU limit alone.
    nested: bool,
    /// The logs of the nested calls that ended, in the order they ended,
    /// and their bytes.
    logs: Vec<String>,
    log_bytes: u64,
    /// The limit the tree ran out of, and why.
    exhausted: Option<(ErrorKind, String)>,
}

impl Tree {
    /// The tree of an outer call made under `limits`.
    #[must_use]
    pub fn new(limits: LibraryLimits) -> Tree {
        Tree {
            limits,
            state: Mutex::new(TreeState::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, TreeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The outer call's limits.
    #[must_use]
    pub fn limits(&self) -> LibraryLimits {
        self.limits
    }

    /// Whether a write of the tree reached the store, or a row says one
    /// may have.
    #[must_use]
    pub fn landed(&self) -> bool {
        self.state().landed
    }

    pub(crate) fn land(&self) {
        self.state().landed = true;
    }

    /// Puts back whether the tree had landed before a write the store
    /// refused, which wrote nothing.
    pub(crate) fn unland_to(&self, was: bool) {
        self.state().landed = was;
    }

    /// Marks the tree as an earlier attempt's, made again (its rows, or
    /// the store's record of a batch at a first inner place, say the call
    /// began): a dependency call of it may have been made then, its write
    /// landed and its row lost, so the caller's gate is not asked before
    /// a dependency call. The dependency's own gate and its batch's guard
    /// still are, until a write of the tree is known to have landed.
    pub fn began(&self) {
        self.state().begun = true;
    }

    /// Whether the tree is an earlier attempt's, made again.
    #[must_use]
    pub fn begun(&self) -> bool {
        self.state().begun
    }

    /// Counts one host call of the tree: the limit it ran out of, when it
    /// did, or when this call is one past `max_calls`.
    pub(crate) fn count_call(&self) -> Result<(), (ErrorKind, String)> {
        let mut st = self.state();
        if let Some(e) = &st.exhausted {
            return Err(e.clone());
        }
        st.calls += 1;
        let max = self.limits.0.max_calls;
        if st.calls > max {
            let e = (
                ErrorKind::CallLimit,
                format!(
                    "the library call and those of its dependencies made more than their {max} host calls"
                ),
            );
            st.exhausted = Some(e.clone());
            return Err(e);
        }
        Ok(())
    }

    /// Adds what an invocation of the tree used, as it ended; a tree that
    /// made a nested call runs out of CPU when it is now over the outer
    /// `cpu_ms` (a call alone is held to it by its service).
    pub(crate) fn spend_cpu(&self, cpu_us: u64) {
        let mut st = self.state();
        st.cpu_us = st.cpu_us.saturating_add(cpu_us);
        let budget = self.limits.0.cpu_ms.saturating_mul(1000);
        if st.nested && st.cpu_us > budget && st.exhausted.is_none() {
            st.exhausted = Some((
                ErrorKind::CpuLimit,
                format!(
                    "the library call and those of its dependencies used more than their {} ms of CPU",
                    self.limits.0.cpu_ms
                ),
            ));
        }
    }

    /// The CPU, in milliseconds, a nested call starting now may use: the
    /// outer `cpu_ms` less what the tree's ended invocations used; `None`
    /// when none is left.
    pub(crate) fn cpu_left_ms(&self) -> Option<u64> {
        let mut st = self.state();
        st.nested = true;
        let used_ms = st.cpu_us.div_ceil(1000);
        Some(self.limits.0.cpu_ms.saturating_sub(used_ms)).filter(|ms| *ms > 0)
    }

    /// Ends the tree on running out of `kind`, unless it ran out already.
    pub(crate) fn exhaust(&self, kind: ErrorKind, message: String) {
        let mut st = self.state();
        if st.exhausted.is_none() {
            st.exhausted = Some((kind, message));
        }
    }

    /// The limit the tree ran out of, and why.
    pub(crate) fn exhausted(&self) -> Option<(ErrorKind, String)> {
        self.state().exhausted.clone()
    }

    /// Keeps the logs of a nested call that ended, as far as the tree's
    /// `max_log_bytes` holds them (each line and its line feed).
    pub(crate) fn keep_logs(&self, lines: Vec<String>) {
        let max = self.limits.0.max_log_bytes;
        let mut st = self.state();
        for line in lines {
            let bytes = line.len() as u64 + 1;
            if st.log_bytes + bytes > max {
                break;
            }
            st.log_bytes += bytes;
            st.logs.push(line);
        }
    }

    /// `own`, the outer call's logs, then the nested calls', as far as
    /// `max_log_bytes` holds them all.
    pub(crate) fn all_logs(&self, own: Vec<String>) -> Vec<String> {
        let max = self.limits.0.max_log_bytes;
        let st = self.state();
        let mut out = Vec::new();
        let mut bytes = 0u64;
        for line in own.into_iter().chain(st.logs.iter().cloned()) {
            bytes += line.len() as u64 + 1;
            if bytes > max {
                break;
            }
            out.push(line);
        }
        out
    }
}
