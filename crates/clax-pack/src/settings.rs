//! The environment's settings that bound a pack (Pack API reference,
//! section 1.5).
//!
//! Each default is a bound Clax already holds the same quantity to,
//! referenced here, except [`SKILLS`] and [`AGENTS`], which no existing
//! bound governs. A file of a pack with no bound of its own here
//! (`pack.json`, `lib.js`, a skill's or agent's `.json`, a case, a
//! fixture) is held to what every file of a version is,
//! [`clax_core::publish::MAX_FILE_BYTES`] ([`crate::file_limit`]).

use clax_surface::Limits;
use clax_surface::wire::PROMPT_BYTES;

/// The most skills one pack holds (`too_many_skills`), by default. No
/// existing bound governs how many skills a run is told of; this one
/// keeps the list a run's prompt names short.
pub const SKILLS: usize = 32;

/// The most agents one pack holds (`too_many_agents`), by default. No
/// existing bound governs how many agents a clax offers; this one keeps
/// what Inspect and the agent list show bounded.
pub const AGENTS: usize = 1024;

/// The sizes and counts a pack is held to. Each is the environment's to
/// choose; [`Settings::default`] gives the reference's defaults. A pack
/// valid under one environment's settings may be refused under smaller
/// ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Packs in one clax (`too_many_packs`). Default
    /// [`clax_surface::MAX_JOINED`], the joined surfaces a run binds: each
    /// pack of the current version joins a run as one.
    pub packs: usize,
    /// The bytes of `surface.d.ts`. Default the surface crate's
    /// `Limits::file_bytes`, what any `.d.ts` definition is read under.
    pub surface_bytes: usize,
    /// The patterns of `needs.db.read`, and of `needs.db.write`, each.
    /// Default [`clax_core::db::MAX_RULES`], the collection patterns a
    /// clax's own document rules may name.
    pub patterns: usize,
    /// Skills in one pack (`too_many_skills`). Default [`SKILLS`].
    pub skills: usize,
    /// Agents in one pack (`too_many_agents`). Default [`AGENTS`].
    pub agents: usize,
    /// The bytes of a skill's `description`, which a run is told as it is
    /// told an operation's doc comment. Default the surface crate's
    /// `Limits::doc_bytes`.
    pub description_bytes: usize,
    /// The bytes of a skill's text, inline or in its file, and so of
    /// each text file under `skills/`: text a run is given as a prompt.
    /// Default [`PROMPT_BYTES`], a registration's prompt file's bound.
    pub text_bytes: usize,
    /// The bytes of an agent's words, inline or in their file, and so of
    /// each text file under `agents/`, and of a variant's words (section
    /// 6.2): text a run is given as a prompt. Default [`PROMPT_BYTES`].
    pub words_bytes: usize,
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
            packs: clax_surface::MAX_JOINED,
            surface_bytes: surface.file_bytes,
            patterns: clax_core::db::MAX_RULES,
            skills: SKILLS,
            agents: AGENTS,
            description_bytes: surface.doc_bytes,
            text_bytes: PROMPT_BYTES,
            words_bytes: PROMPT_BYTES,
            refusals: surface.manifest_errors,
            json_nesting: surface.value_depth,
        }
    }
}
