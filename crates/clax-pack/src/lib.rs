//! Packs: how a clax organizes its code
//! (`docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md`, the Pack
//! API reference, which this crate's documentation cites by section).
//!
//! A pack is a directory `packs/<name>/` of a clax: a manifest
//! (`pack.json`), a surface (`surface.d.ts`) and a library, its modules:
//! `lib.js`, whose exports are the pack's operations, and the `.js` files
//! it imports. Imports stay within a pack; another pack is reached only
//! through the calls `needs.packs` declares. This crate is what is a pure
//! function of a clax's files:
//!
//! - [`check`] checks every pack of a clax, given its files in memory, by
//!   path from its root, and the names a host's surface may not take
//!   (`clax_surface::Reserved`, of Clax's own surface, which the caller
//!   has), and answers a [`Report`]: each [`Refusal`], with its stable
//!   [`Code`], its file, its [`Place`] and a message, in the order of
//!   section 9, one at most for each file; each [`Pack`] as far as it
//!   was read; and each [`ValidPack`], a pack that passed every check:
//!   its [`Manifest`], its surface (a `clax_surface::Definition`), its
//!   [`Library`] and its [`PackHash`] (section 8), which only a valid pack
//!   has;
//! - [`read_module`] reads one module without running it (sections 5.1
//!   to 5.4), and [`resolve`] says where one of its imports leads;
//!   [`Library::page_module`] is the one module the clax's own page runs
//!   a pack's library as (section 6.1);
//! - [`manifest::read`] checks `pack.json` alone;
//! - [`CollectionPattern`] and [`covered`] are `needs.db`'s patterns and
//!   whether they reach a collection (section 3);
//! - [`pack_hash`] is the pack hash;
//! - [`runtime`] holds what a library sees when it runs: its `clax`'s
//!   declaration and the bounds of a call.
//!
//! It holds no file, clock or thread of its own, and builds for wasm32:
//! reading a directory from disk is its caller's.

mod check;
pub mod collection;
mod doc;
mod hash;
mod library;
pub mod manifest;
mod module;
mod refusal;
pub mod runtime;
mod settings;
mod surface;
pub mod text;
pub mod version;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

pub use check::{
    CLAX_JSON, Disk, Files, PACKS_DIR, Pack, Report, ValidPack, check, check_read, file_limit,
    too_large,
};
pub use collection::{CollectionPattern, PatternError, covered};
pub use hash::{PackHash, pack_hash};
pub use library::{
    ENTRY, Library, MODULE_PREFIX, ModuleLines, PageModule, export_refused, is_module, resolve,
};
pub use manifest::{MAX_CHAIN, Manifest};
pub use module::{
    Bindings, Export, Import, Kind, Module, RESERVED_PREFIX, SHADOWED, module_answer_from_json,
    read_module, read_module_json,
};
pub use refusal::{Code, Fail, Place, Refusal, Step};
pub use settings::{MODULES, PACKS, Settings};
pub use surface::{below, read_surface};
pub use version::{SPOKEN, Version};
