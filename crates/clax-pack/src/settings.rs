//! The environment's settings that bound a pack (Pack API reference,
//! section 1.5).

/// The sizes and counts a pack is held to. Each is the environment's to
/// choose; [`Settings::default`] gives the reference's defaults. A pack
/// valid under one environment's settings may be refused under smaller
/// ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Packs in one clax (`too_many_packs`). Default 7, the joined
    /// surfaces a run binds.
    pub packs: usize,
    /// The bytes of `pack.json`. Default 64 KiB.
    pub manifest_bytes: usize,
    /// The bytes of each skill file and each agent file. Default 64 KiB.
    pub entry_bytes: usize,
    /// The bytes of each case file. Default 1 MiB.
    pub case_bytes: usize,
    /// The bytes of `surface.d.ts`. Default 64 KiB, the surface crate's
    /// `Limits::file_bytes`.
    pub surface_bytes: usize,
    /// The bytes of `lib.js`. Default 256 KiB.
    pub library_bytes: usize,
    /// The patterns of `needs.db.read`, and of `needs.db.write`, each.
    /// Default 64.
    pub patterns: usize,
    /// Skills in one pack (`too_many_skills`). Default 32.
    pub skills: usize,
    /// Agents in one pack (`too_many_agents`). Default 1,024.
    pub agents: usize,
    /// The bytes of a skill's `description`. Default 256.
    pub description_bytes: usize,
    /// The bytes of a skill's text, inline or in its file, and so of
    /// each text file under `skills/`. Default 16 KiB.
    pub text_bytes: usize,
    /// The bytes of an agent's words, inline or in their file, and so of
    /// each text file under `agents/`. Default 16 KiB.
    pub words_bytes: usize,
    /// The bytes of a variant's words (section 6.2). Default 4 KiB.
    pub variant_words_bytes: usize,
    /// The refusals one check reports; the report then says how many
    /// files' refusals it leaves out. Default 64.
    pub refusals: usize,
    /// How deep the arrays and objects of a JSON file of a pack nest:
    /// deeper is `invalid_json`. Default 128, what `serde_json` reads by
    /// default and the surface crate's `Limits::value_depth`.
    pub json_nesting: usize,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            packs: 7,
            manifest_bytes: 64 * 1024,
            entry_bytes: 64 * 1024,
            case_bytes: 1024 * 1024,
            surface_bytes: 64 * 1024,
            library_bytes: 256 * 1024,
            patterns: 64,
            skills: 32,
            agents: 1024,
            description_bytes: 256,
            text_bytes: 16 * 1024,
            words_bytes: 16 * 1024,
            variant_words_bytes: 4 * 1024,
            refusals: 64,
            json_nesting: 128,
        }
    }
}
