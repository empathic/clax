//! The environment's settings that bound a pack (Pack API reference,
//! section 1.4).
//!
//! A default is a bound Clax already holds the same quantity to, named
//! here, where one exists; [`PACKS`] and [`MODULES`] are chosen. A file
//! of a pack with no bound of its own here (`pack.json`, a module) is
//! held to what every file of a version is,
//! [`clax_core::publish::MAX_FILE_BYTES`] ([`crate::file_limit`]).

use clax_surface::Limits;

/// The most packs one clax lists (`too_many_packs`), by default. No
/// existing bound governs it: a clax's packs are pieces of one page's
/// code, and a few keep each one's boundary readable.
pub const PACKS: usize = 7;

/// The most modules (`.js` files) one pack holds (`too_many_modules`), by
/// default. No existing bound governs it: it keeps a pack's module graph
/// one a reader can hold in mind, and the page's one module of the pack
/// (section 6.1) a short list of functions.
pub const MODULES: usize = 32;

/// The sizes and counts a pack is held to. Each is the environment's to
/// choose; [`Settings::default`] gives the reference's defaults. A pack
/// valid under one environment's settings may be refused under smaller
/// ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Packs in one clax (`too_many_packs`). Default [`PACKS`].
    pub packs: usize,
    /// The bytes of `surface.d.ts`. Default the surface crate's
    /// `Limits::file_bytes`, what any `.d.ts` definition is read under.
    pub surface_bytes: usize,
    /// The patterns of `needs.db.read`, and of `needs.db.write`, each.
    /// Default [`clax_core::db::MAX_RULES`], the collection patterns a
    /// clax's own document rules may name.
    pub patterns: usize,
    /// Modules in one pack (`too_many_modules`). Default [`MODULES`].
    pub modules: usize,
    /// The bytes of a pack's modules together (`too_large`): the page
    /// loads them as one module (section 6.1), so they are held to what
    /// one file of a version is, [`clax_core::publish::MAX_FILE_BYTES`].
    pub library_bytes: usize,
    /// The refusals one check reports; the report then says how many
    /// files' refusals it leaves out. Default the surface crate's
    /// `Limits::manifest_errors`, how many mistakes of a definition are
    /// said.
    pub refusals: usize,
    /// How deep the arrays and objects of a JSON file of a pack nest:
    /// deeper is `invalid_json`. Default the surface crate's
    /// `Limits::value_depth`, what `serde_json` reads by default.
    pub json_nesting: usize,
}

impl Default for Settings {
    fn default() -> Settings {
        let surface = Limits::default();
        Settings {
            packs: PACKS,
            surface_bytes: surface.file_bytes,
            patterns: clax_core::db::MAX_RULES,
            modules: MODULES,
            library_bytes: usize::try_from(clax_core::publish::MAX_FILE_BYTES)
                .unwrap_or(usize::MAX),
            refusals: surface.manifest_errors,
            json_nesting: surface.value_depth,
        }
    }
}
