//! Packs: how a clax carries its own agents
//! (`docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`, the
//! Pack API reference, which this crate's documentation cites by
//! section).
//!
//! A pack is a directory `packs/<name>/` of a clax: a manifest
//! (`pack.json`), a surface (`surface.d.ts`), a library (`lib.js`), and
//! its skills, agents and cases. This crate is what is a pure function of
//! a clax's files:
//!
//! - [`check`] checks every pack of a clax, given its files in memory, by
//!   path from its root, and the names a host's surface may not take
//!   (`clax_surface::Reserved`, of Clax's own surface, which the caller
//!   has), and answers a [`Report`]: each [`Refusal`], with its stable
//!   [`Code`], its file, its [`Place`] and a message, in the order of
//!   section 11, one at most for each file; each [`Pack`] as far as it
//!   was read; and each [`ValidPack`], a pack that passed every check:
//!   its [`Manifest`], its surface (a `clax_surface::Definition`), who
//!   answers each operation ([`Answerers`]), its [`Library`], its
//!   [`Skill`]s, [`Agent`]s and [`Case`]s, and its [`PackHash`]
//!   (section 10), which only a valid pack has;
//! - [`read_library`] reads `lib.js` as a module without running it
//!   (section 8.3); [`Library::stripped`] is its text with the export
//!   syntax blanked (S′ of section 8.4), [`library_body`] the body
//!   the sandbox runs for one call, and [`page_module`] the module the
//!   clax's own page runs it as (section 8.11);
//! - [`manifest::read`], [`read_skill`], [`read_agent`] and [`read_case`]
//!   check one file each, and [`variant::check_write`] a write of a
//!   variant (section 6.4), which [`variant::WriteCheck`] makes of every
//!   document write an artifact's store makes;
//! - [`approved::approved_agent`] reads an agent from the files an
//!   approval kept of its pack's hash, and [`approved::resolve`] what a
//!   run of it, or of a variant of it, holds, or why its start is refused
//!   (sections 5.5, 6.5 and 11.2);
//! - [`CollectionPattern`] and [`covered`] are `needs.db`'s patterns and
//!   whether they reach a collection (section 3);
//! - [`pack_hash`] is the pack hash;
//! - [`judge_case`] judges a case by what its call was [`Observed`] to
//!   do, with section 7.4's [`json_equal`] and [`documents_diff`],
//!   into a [`Verdict`] (running the call is `clax-pack-run`'s); an
//!   eval ([`EvalCase`], Pack API 1.1, section 7.7) is a [`Case`] too,
//!   read with the rest; [`judge_eval`] judges one trial of it by what
//!   its run was [`EvalObserved`] to do, into a [`TrialVerdict`],
//!   [`case_status`] a tier's trials, and [`cheapest`] the tiers (running
//!   the trials is the server's).
//!
//! It holds no file, clock or thread of its own, and builds for wasm32:
//! reading a directory from disk is its caller's.

pub mod approved;
mod check;
pub mod collection;
mod doc;
mod entries;
mod eval;
mod eval_case;
mod hash;
mod library;
pub mod manifest;
mod refusal;
mod settings;
mod surface;
pub mod text;
pub mod variant;
mod verdict;
pub mod version;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

pub use check::{
    CLAX_JSON, Disk, PACKS_DIR, Pack, Report, ValidPack, check, check_read, file_limit, too_large,
};
pub use collection::{CollectionPattern, PatternError, covered};
pub use entries::{
    Agent, Case, Documents, Files, LibraryTest, Limits, Outcome, Skill, Store, Text, read_agent,
    read_case, read_skill,
};
pub use eval::{
    End, EvalObserved, Failure, TrialVerdict, case_status, cheapest, judge_eval, matches,
};
pub use eval_case::{
    AgentKinds, AgentOf, DocumentCount, EvalCase, EvalExpect, FIXTURES_DIR, Matcher, PageAnswer,
    PageReply, fixture_path,
};
pub use hash::{PackHash, pack_hash};
pub use library::{
    BODY_PREFIX, Export, Library, MODULE_PREFIX, SHADOWED, library_answer_from_json, library_body,
    page_module, read_library, read_library_json, strip_exports,
};
pub use manifest::{Manifest, PLACE_LEVELS};
pub use refusal::{Code, Fail, Place, Refusal, Step};
pub use settings::{AGENTS, SKILLS, Settings};
pub use surface::{Answerers, PASSED_ON, PackSurface, below, read_surface};
pub use variant::{VARIANTS, Variant};
pub use verdict::{
    Differ, DocsDiff, Observed, Status, Verdict, documents_diff, json_equal, judge_case,
};
pub use version::{SPOKEN, Version};
