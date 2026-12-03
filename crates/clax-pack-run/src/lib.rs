//! A pack's library runtime (the Pack API reference,
//! `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`,
//! section 8, which this crate's documentation cites by section).
//!
//! A pack's library answers its library operations: each call runs
//! `lib.js` in a fresh sandbox of its own, whose `clax` holds a library's
//! five `db` operations and `clax.error`. This crate is that runtime, with
//! what it reaches injected, so a run and a pack's test drive it alike:
//!
//! - [`LibraryHost`] is the host the library's script calls: each inner
//!   call answered from its row of the [`InnerJournal`] when it has one,
//!   else checked in the order of section 8.5 (its arguments against
//!   [`library_definition`], one write, the pack's `needs`, the [`Gate`],
//!   the pins of section 8.6) and answered by the [`LibraryDocs`], and
//!   its outcome kept as its row;
//! - [`LibraryDocs`] are the documents as the call's person reaches them,
//!   [`ScratchDocs`] a scratch store in memory (section 7.4);
//! - [`InnerJournal`] is the journal of a call's inner calls,
//!   [`MemoryJournal`] one in memory; [`inner_seq`] is the place a run
//!   keeps an inner call's row at, and [`seed_of`] a call's seed;
//! - [`call_library`] runs one [`LibraryCall`] in a fresh sandbox with a
//!   [`LibraryHost`] and settles it as section 8.8 says
//!   ([`LibraryOutcome`]);
//! - [`run_case`] runs one of a pack's cases on a scratch store, and
//!   [`run_cases`] runs and judges them (`clax_pack::judge_case`);
//! - [`build_key`] is the build a pack's test results are kept under
//!   (section 9.2), and [`LIBRARY_RUNTIME`] the revision of what a library
//!   observes that it names.
//!
//! It runs no sandbox of its own: the caller hands it one (the
//! `clax_bot_sandbox::Sandbox` contract), and it depends on no
//! implementation.
//!
//! # Driving it from a run
//!
//! A run calls [`call_library`] with its own implementations of the three
//! seams, and seeds the call with [`seed_of`] its outer call's operation
//! ID and freezes its clock at the step's time.
//!
//! - [`InnerJournal`] over its call journal: each row at
//!   [`inner_seq`]`(outer_seq, &[i])`, and [`InnerJournal::op_id`] the
//!   operation ID `bot:<run>:<step>:<that place>`, digest
//!   `<op>:<args_hash>` (`CallEntry::op_id` of the row's entry).
//! - [`LibraryDocs`] over the clax's artifact store as the run's person
//!   (`lww` off, the clax's db rules from [`LibraryDocs::rules`]). Its
//!   [`LibraryDocs::batch`] first answers from the artifact store's
//!   `AppData::applied_batch` under the call's operation ID, when it holds
//!   one, before anything that could refuse; else calls
//!   `clax_store::app_data::shim::Docs::doc_batch_journaled` (or the
//!   server's host doing the same: `Store::app_write_begin`, the batch
//!   under the entry's operation ID, `Store::journal_app_write`) with the
//!   inner call's `CallEntry` and, as its guard, the write check of the
//!   gate (the hash in force or serving and allowed to write, the person
//!   still reaching the clax), and `answer` =
//!   `clax_store::docs::batch_answer`, so the row is journaled in the
//!   write's transaction and the host's later [`InnerJournal::keep`]
//!   finds it there.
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
mod usage;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

pub use build::{LIBRARY_RUNTIME, build_key};
pub use call::{
    LibraryCall, LibraryEnd, LibraryLimits, LibraryOutcome, LibraryUsage, call_library,
    call_library_at,
};
pub use case::{run_case, run_cases};
pub use deps::{Deps, Flat, Level, MemoryLevel, Tree};
pub use docs::{InnerWrite, LibraryDocs, ScratchDocs, WriteError};
pub use host::{
    AllowAll, CODE_ONE_WRITE, CODE_REPLAY_DIVERGED, Gate, LIBRARY_OPS, LibraryHost, Nest,
    library_definition,
};
pub use journal::{
    INNER_SEQ, InnerJournal, InnerRow, MAX_INNER_CALLS, MAX_OUTER_SEQ, MemoryJournal, PLACE_LEVELS,
    args_hash, inner_seq, seed_of,
};
pub use settle::{CODE_PROVIDER_ERROR, MESSAGE_BYTES, cut};
