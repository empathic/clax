//! A pack's library runtime (the Pack API reference,
//! `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`,
//! section 8, which this crate's documentation cites by section).
//!
//! A pack's library answers its library operations: the clax's libraries
//! are loaded, each as the module `packs/<name>/lib.js`, into one library
//! service (`clax_bot_sandbox::Service`), whose operations a caller
//! invokes while it holds the service, each pack's `clax` holding a
//! library's five `db` operations, its dependencies' operations and
//! `clax.error`. This crate is that runtime, with what it reaches
//! injected, so a run and a pack's test drive it alike:
//!
//! - [`LibraryHost`] is the host the library's script calls: each inner
//!   call answered from its row of the [`InnerJournal`] when it has one,
//!   else checked in the order of section 8.5 (its arguments against
//!   [`library_definition`], one write, the pack's `needs`, the [`Gate`],
//!   the pins of section 8.6) and answered by the [`LibraryDocs`], and
//!   its outcome kept as its row;
//! - [`LibraryDocs`] are the documents as the call's person reaches them,
//!   [`ScratchDocs`] a scratch store in memory (section 7.4) or an eval's
//!   trial's, kept where its host keeps [`TrialStores`] (section 7.7;
//!   [`FileTrialStores`] natively);
//! - [`InnerJournal`] is the journal of a call's inner calls,
//!   [`MemoryJournal`] one in memory; [`inner_seq`] is the place a run
//!   keeps an inner call's row at, and [`seed_of`] a call's seed;
//! - [`call_library_at`] invokes one [`LibraryCall`] on the service of
//!   its [`Deps`] ([`service_spec`] says what a service holds) with a
//!   [`LibraryHost`] and settles it as section 8.8 says
//!   ([`LibraryOutcome`]); [`call_library`] makes one call on a service
//!   of its own;
//! - [`run_case`] runs one of a pack's cases on a scratch store, and
//!   [`run_cases`] runs and judges them (`clax_pack::judge_case`);
//! - [`build_key`] is the build a pack's test results are kept under
//!   (section 9.2), and [`LIBRARY_RUNTIME`] the revision of what a library
//!   observes that it names.
//!
//! It runs no sandbox of its own: the caller hands it one, or the service
//! one made (the `clax_bot_sandbox::Sandbox` contract), and it depends on
//! no implementation.
//!
//! # Driving it from a run
//!
//! A run calls [`call_library_at`] on the step's service with its own
//! implementations of the three seams, and seeds the call with [`seed_of`] its outer call's operation
//! ID and freezes its clock at the step's time.
//!
//! - [`InnerJournal`] over its call journal: each row at
//!   [`inner_seq`]`(outer_seq, &[i])`, and [`InnerJournal::op_id`] the
//!   operation ID `bot:<run>:<step>:<that place>`, digest
//!   `<op>:<args_hash>` (`CallEntry::op_id` of the row's entry).
//! - [`LibraryDocs`] over the clax's artifact store as the run's person
//!   (`lww` off, the clax's db rules from [`LibraryDocs::rules`]). Its
//!   [`LibraryDocs::batch`] goes through `clax_store::landed::app_write`
//!   with the inner call's `CallEntry`: the artifact store's `applied`
//!   under the call's operation ID answered before anything that could
//!   refuse; as its guard, the write check of the gate (the hash in force
//!   or serving and allowed to write, the person still reaching the
//!   clax); the batch under the operation ID; and its row
//!   (`clax_store::docs::batch_answer`) with no guard, which the host's
//!   later [`InnerJournal::keep`] finds.
//! - [`Gate`] over its approvals, for reads ([`Gate::check`]`(false)`),
//!   and for a batch as [`LibraryDocs::batch`] calls it.
//!
//! A call that ends [`LibraryEnd::Interrupted`] is run again, the same
//! call over the same journal and place, before the script is answered.

mod build;
mod call;
mod case;
mod deps;
mod docs;
mod host;
mod journal;
mod settle;
mod trials;
mod usage;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

pub use build::{LIBRARY_RUNTIME, build_key};
pub use call::{
    LibraryCall, LibraryEnd, LibraryLimits, LibraryOutcome, LibraryUsage, call_library,
    call_library_at,
};
pub use case::{
    ATTEMPTS, run_case, run_case_for, run_case_metered, run_cases, run_cases_for, run_cases_metered,
};
pub use deps::{Deps, Flat, Level, MemoryLevel, Tree, service_spec};
pub use docs::{InnerWrite, LibraryDocs, ScratchDocs, gate_error};
pub use host::{
    AllowAll, CODE_ONE_WRITE, CODE_REPLAY_DIVERGED, Gate, LIBRARY_OPS, LibraryHost, Nest,
    library_definition,
};
pub use journal::{
    INNER_SEQ, InnerJournal, InnerRow, MAX_INNER_CALLS, MAX_OUTER_SEQ, MemoryJournal, PLACE_LEVELS,
    args_hash, inner_seq, seed_of, trace_seq,
};
pub use settle::{CODE_PROVIDER_ERROR, MESSAGE_BYTES, cut};
pub use trials::{FileTrialStores, Seed, TrialStores};
