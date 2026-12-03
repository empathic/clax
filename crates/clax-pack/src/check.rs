//! The check of a clax's packs, in the order of the Pack API reference's
//! section 11.

use crate::collection::covered;
use crate::doc::{self, array, at, idx, object, ptr, string};
use crate::entries::{Agent, Case, Files, Skill, Text, read_agent, read_case, read_skill};
use crate::eval_case::AgentKinds;
use crate::hash::{PackHash, pack_hash};
use crate::library::{Library, read_library};
use crate::manifest::{self, Manifest};
use crate::refusal::{Code, Fail, Place, Refusal, Step};
use crate::settings::Settings;
use crate::surface::{Answerers, Answers, PackSurface, check_page, content_result, read_surface};
use crate::text::{self, NameOf, bad_name, name_ok, path_ok};
use crate::version::Version;
use clax_core::db::Rules;
use clax_surface::json::quoted;
use clax_surface::{Definition, Reserved};
use std::collections::{BTreeMap, BTreeSet};

/// The path of the clax's manifest, from its root.
pub const CLAX_JSON: &str = "clax.json";
/// The directory that holds a clax's packs, from its root.
pub const PACKS_DIR: &str = "packs";

/// One pack of a clax, as far as it was read: what a report shows of a
/// pack, refused or not. A pack that passed every check is a
/// [`ValidPack`], which alone has a hash.
#[derive(Clone, Debug, PartialEq)]
pub struct Pack {
    /// Its name, its directory's.
    pub name: String,
    /// Its files, by path from its directory.
    pub files: Files,
    /// Its manifest, when `pack.json` was read without a refusal.
    pub manifest: Option<Manifest>,
    /// Its surface, when `surface.d.ts` was read without a refusal.
    pub surface: Option<Definition>,
    /// Who answers each operation, when the manifest's `page` and the
    /// surface agree.
    pub answerers: Option<Answerers>,
    /// Its library, when `lib.js` was read without a refusal.
    pub library: Option<Library>,
    /// Its skills read without a refusal, by name.
    pub skills: BTreeMap<String, Skill>,
    /// Its agents read without a refusal, by name.
    pub agents: BTreeMap<String, Agent>,
    /// Its cases read without a refusal, by name.
    pub cases: BTreeMap<String, Case>,
}

impl Pack {
    /// The text `t` is, from this pack's files.
    #[must_use]
    pub fn text<'a>(&'a self, t: &'a Text) -> Option<&'a str> {
        t.resolve(&self.files)
    }
}

/// A pack that passed every check of section 11, and every pack it
/// depends on too: what a later step runs, binds and tests.
/// Only [`check`] makes one, and only a valid pack has a [`PackHash`].
///
/// Only [`check`] and [`check_read`] make one: it is `#[non_exhaustive]`,
/// so no other crate can build one, and a `ValidPack` another crate holds
/// came from a check. Its fields are public to read; a caller that changes
/// one has a value the checks did not make.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ValidPack {
    /// Its name, its directory's and its surface's.
    pub name: String,
    /// Its files, by path from its directory: what its hash covers.
    pub files: Files,
    pub manifest: Manifest,
    /// Its surface, read as a host's.
    pub surface: Definition,
    /// Who answers each operation (section 2.1).
    pub answerers: Answerers,
    /// Its library: `Some` exactly when the library answers an
    /// operation, and then it exports exactly those operations.
    pub library: Option<Library>,
    pub skills: BTreeMap<String, Skill>,
    pub agents: BTreeMap<String, Agent>,
    pub cases: BTreeMap<String, Case>,
    /// Its hash (section 10), over the hashes of the packs it depends on.
    pub hash: PackHash,
}

impl ValidPack {
    /// The text `t` is, from this pack's files.
    #[must_use]
    pub fn text<'a>(&'a self, t: &'a Text) -> Option<&'a str> {
        t.resolve(&self.files)
    }

    /// The operations the library answers, each by its name below the
    /// surface with the local name of the `async function` its export is
    /// bound to, in the surface's order.
    #[must_use]
    pub fn library_functions(&self) -> Vec<(&str, &str)> {
        let Some(library) = &self.library else {
            return Vec::new();
        };
        self.answerers
            .library
            .iter()
            .filter_map(|op| library.local(op).map(|local| (op.as_str(), local)))
            .collect()
    }

    /// The module a library service loads for the pack (section 8.4,
    /// [`crate::service_module`]), when the pack has a library.
    #[must_use]
    pub fn service_module(&self) -> Option<String> {
        self.library.as_ref().map(Library::service_module)
    }

    /// The module the clax's own page runs the library as (section 8.11,
    /// [`crate::page_module`]), when the pack has a library.
    #[must_use]
    pub fn page_module(&self) -> Option<String> {
        self.library.as_ref().map(Library::page_module)
    }

    /// Whether the library may read `collection` (section 3.2), under
    /// the clax's own db rules `rules`.
    #[must_use]
    pub fn may_read(&self, collection: &str, rules: &Rules) -> bool {
        covered(&self.manifest.read, collection, rules)
    }

    /// Whether the library may write `collection` (section 3.2), under
    /// the clax's own db rules `rules`.
    #[must_use]
    pub fn may_write(&self, collection: &str, rules: &Rules) -> bool {
        covered(&self.manifest.write, collection, rules)
    }
}

/// What a check of a clax's packs found.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The refusals, in the order of section 11: the clax's first, then
    /// each pack's in the order `clax.json` lists the packs, each pack's
    /// by step and then by file. At most [`Settings::refusals`], and at
    /// most one for each file.
    pub refusals: Vec<Refusal>,
    /// How many files have a refusal the report leaves out, beyond
    /// [`Settings::refusals`].
    pub unread: usize,
    /// The packs `clax.json` lists whose directory there is, in its
    /// order, as far as each was read: the first `Settings::packs` it
    /// lists, the others not being checked.
    pub packs: Vec<Pack>,
    /// The packs that passed every check, in the same order.
    pub valid: Vec<ValidPack>,
}

impl Report {
    /// Whether nothing was refused.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.refusals.is_empty() && self.unread == 0
    }
}

/// What a file of a pack is, by its place in the layout (section 1.2).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Manifest,
    Surface,
    Library,
    Skill(String),
    Agent(String),
    Case(String),
    /// A text file under `skills/`, `agents/` or `cases/`.
    Text(&'static str),
    /// A `.json` file below `cases/fixtures/`: the documents an eval's
    /// `fixture` names (section 7.7), from Pack API 1.1. Taken only once
    /// the pack's version is known ([`fixtures_stage`]).
    Fixture,
}

/// Why a `.json` file is in no place of a 1.0 pack's layout (step `B1`):
/// what is said of a fixture's file in a pack that does not name 1.1 or
/// later.
const JSON_PLACE: &str = "a `.json` file of a pack is `pack.json`, or an entry directly in `skills/`, `agents/` or `cases/`";

/// The role of the file at `rel` from a pack's directory (steps `B1`
/// and `B3`).
fn role(rel: &str) -> Result<Role, Fail> {
    let unexpected = |why: &str| Fail::new(Step::B1, Code::UnexpectedFile, Place::Whole, why);
    // An entry whose name is too long for its file to be one segment is
    // refused for its name, not its path.
    if let Some((dir, file)) = rel.split_once('/')
        && let Some(name) = file.strip_suffix(".json")
        && !name.contains('/')
        && !name.starts_with('.')
        && let Some(of) = match dir {
            "skills" => Some(NameOf::Skill),
            "agents" => Some(NameOf::Agent),
            "cases" => Some(NameOf::Case),
            _ => None,
        }
        && file.len() > crate::text::NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(Fail::new(
            Step::B3,
            Code::InvalidName,
            Place::Whole,
            bad_name(name, of),
        ));
    }
    if !path_ok(rel) {
        return Err(unexpected(
            "the path breaks a pack's path rules: segments of ASCII letters, digits, `_`, `-` and `.`, none starting with `.`, each at most 64 bytes, at most 8 below the pack",
        ));
    }
    let (first, rest) = match rel.split_once('/') {
        None => {
            return match rel {
                "pack.json" => Ok(Role::Manifest),
                "surface.d.ts" => Ok(Role::Surface),
                "lib.js" => Ok(Role::Library),
                _ => Err(unexpected(
                    "a pack's directory holds `pack.json`, `surface.d.ts`, `lib.js`, `skills/`, `agents/` and `cases/`, and nothing else",
                )),
            };
        }
        Some(split) => split,
    };
    let dir: &'static str = match first {
        "skills" => "skills",
        "agents" => "agents",
        "cases" => "cases",
        _ => {
            return Err(unexpected(
                "a pack's directory holds `pack.json`, `surface.d.ts`, `lib.js`, `skills/`, `agents/` and `cases/`, and nothing else",
            ));
        }
    };
    if let Some(name) = rest.strip_suffix(".json") {
        if dir == "cases"
            && rest
                .strip_prefix(crate::eval_case::FIXTURES_DIR)
                .is_some_and(|r| r.starts_with('/'))
        {
            return Ok(Role::Fixture);
        }
        if rest.contains('/') {
            return Err(unexpected(JSON_PLACE));
        }
        let of = match dir {
            "skills" => NameOf::Skill,
            "agents" => NameOf::Agent,
            _ => NameOf::Case,
        };
        if !name_ok(name, of) {
            return Err(Fail::new(
                Step::B3,
                Code::InvalidName,
                Place::Whole,
                bad_name(name, of),
            ));
        }
        return Ok(match of {
            NameOf::Skill => Role::Skill(name.to_string()),
            NameOf::Agent => Role::Agent(name.to_string()),
            _ => Role::Case(name.to_string()),
        });
    }
    if rest.ends_with(".md") || rest.ends_with(".txt") {
        return Ok(Role::Text(dir));
    }
    Err(unexpected(
        "a file under `skills/`, `agents/` or `cases/` is an entry (`.json`) or a text file an entry names (`.md`, `.txt`)",
    ))
}

/// The size limit of a file of `role`: the surface's and the prompt
/// texts' own, and for every other file what any file of a version is
/// held to ([`clax_core::publish::MAX_FILE_BYTES`]).
fn limit(role: &Role, settings: &Settings) -> usize {
    match role {
        Role::Surface => settings.surface_bytes,
        Role::Text("skills") => settings.text_bytes,
        Role::Text("agents") => settings.words_bytes,
        _ => usize::try_from(clax_core::publish::MAX_FILE_BYTES).unwrap_or(usize::MAX),
    }
}

/// The size limit of the file at `path` from the clax's root
/// (`packs/board/lib.js`), under `settings`: what step `B4` holds it to.
/// `None` for a path outside a pack's directory or with no place in its
/// layout, which a check refuses whatever its size. A reader of a
/// directory reads a file up to one byte past it, enough to have it
/// refused for its size ([`Disk::cut`]).
#[must_use]
pub fn file_limit(path: &str, settings: &Settings) -> Option<usize> {
    let rest = path.strip_prefix(PACKS_DIR)?.strip_prefix('/')?;
    let (_, rel) = rest.split_once('/')?;
    role(rel).ok().map(|r| limit(&r, settings))
}

/// The message of step `B4`'s refusal of a file of `size` bytes over the
/// limit `max`.
#[must_use]
pub fn too_large(size: usize, max: usize) -> String {
    format!("the file is {size} bytes, and the limit is {max}")
}

/// What a check reads of `clax.json`.
#[derive(Default)]
struct Listing {
    /// The names `bot.packs` lists, in its order.
    names: Vec<String>,
    /// Whether `capabilities` declares `db`, which a pack that reaches
    /// documents needs (step `C16`); `None` when a publish refuses the
    /// file, and so what it declares is not known.
    db: Option<bool>,
    /// Why a publish refuses the file, as `clax_core::manifest::read` or
    /// `clax_core::capabilities::validate` says it, when it does: a
    /// refusal at `A1` unless a more precise one of `A2` or `A3` is made.
    refused: Option<String>,
}

/// The names `clax.json` lists in `bot.packs`, in its order (step `A1`),
/// whether it declares the `db` capability, and why a publish would
/// refuse it. No `clax.json` lists none. The file is read as strictly as
/// a publish reads it, and more: a key repeated in an object is refused
/// here (`invalid_json`), where Clax's reader takes the last.
fn listing(bytes: Option<&Vec<u8>>, settings: &Settings) -> Result<Listing, Fail> {
    let Some(bytes) = bytes else {
        return Ok(Listing::default());
    };
    // As Clax reads it: one byte-order mark skipped.
    let unmarked = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(unmarked).map_err(|_| {
        Fail::new(
            Step::A1,
            Code::InvalidJson,
            Place::Line(1),
            "`clax.json` is not UTF-8",
        )
    })?;
    let node = doc::read(text, Step::A1, settings.json_nesting)?;
    let root = object(&node, "", Step::A1, "`clax.json`")?;
    let mut names = Vec::new();
    if let Some(bot) = doc::get(root, "bot") {
        let bot = object(bot, "/bot", Step::A1, "`bot`")?;
        if let Some(packs) = doc::get(bot, "packs") {
            let items = array(packs, "/bot/packs", Step::A1)?;
            names = items
                .iter()
                .enumerate()
                .map(|(i, n)| string(n, &idx("/bot/packs", i), Step::A1).map(str::to_string))
                .collect::<Result<_, _>>()?;
        }
    }
    // What a publish takes: Clax's own reader, and the capabilities'
    // validator, which decides what declares `db`.
    let (db, refused) = match clax_core::manifest::read(bytes) {
        Err(e) => (None, Some(e.to_string())),
        Ok(m) => match clax_core::capabilities::validate(&m.capabilities) {
            Err(e) => (None, Some(e.to_string())),
            Ok(()) => (
                Some(
                    m.capabilities
                        .get("db")
                        .is_some_and(serde_json::Value::is_object),
                ),
                None,
            ),
        },
    };
    Ok(Listing { names, db, refused })
}

/// The refusal of `clax.json`'s listing, beyond its reading (steps `A2`,
/// `A3`, `A6`), and the names that keep the grammar, each once, in the
/// listing's order: the first `Settings::packs` of them are checked.
fn listed(names: &[String], settings: &Settings) -> (Option<Fail>, Vec<String>) {
    let mut seen = BTreeSet::new();
    let mut dup = None;
    for (i, n) in names.iter().enumerate() {
        if !seen.insert(n.as_str()) && dup.is_none() {
            dup = Some(at(
                Step::A2,
                Code::DuplicateEntry,
                &idx("/bot/packs", i),
                format!(
                    "the pack `{}` is listed twice: list each pack once",
                    quoted(n)
                ),
            ));
        }
    }
    let bad = names
        .iter()
        .enumerate()
        .find(|(_, n)| !name_ok(n, NameOf::Pack))
        .map(|(i, n)| {
            at(
                Step::A3,
                Code::InvalidName,
                &idx("/bot/packs", i),
                bad_name(n, NameOf::Pack),
            )
        });
    let mut keep = Vec::new();
    let mut once = BTreeSet::new();
    for n in names {
        if name_ok(n, NameOf::Pack) && once.insert(n.as_str()) {
            keep.push(n.clone());
        }
    }
    let count = seen.len();
    let many = (count > settings.packs).then(|| {
        at(
            Step::A6,
            Code::TooManyPacks,
            "/bot/packs",
            format!(
                "the clax lists {count} packs, and the limit is {}",
                settings.packs
            ),
        )
    });
    (dup.or(bad).or(many), keep)
}

/// A pack being checked.
struct Work {
    pack: Pack,
    roles: BTreeMap<String, Role>,
    /// The files with a refusal, by path from the pack's directory.
    refused: BTreeSet<String>,
    refusals: Vec<Refusal>,
}

impl Work {
    fn refuse(&mut self, rel: &str, fail: Fail) {
        if self.refused.insert(rel.to_string()) {
            let file = format!("{PACKS_DIR}/{}/{rel}", self.pack.name);
            self.refusals.push(fail.of(file));
        }
    }

    /// The text of the file at `rel`, when it is there and passed the
    /// checks of its files.
    fn text(&self, rel: &str) -> Option<&str> {
        if self.refused.contains(rel) {
            return None;
        }
        self.pack
            .files
            .get(rel)
            .and_then(|b| std::str::from_utf8(b).ok())
    }
}

/// Checks the packs of the clax whose files are `files`, by path from
/// its root, `/` between segments (`packs/board/pack.json`), in the
/// order of section 11. `reserved` is what a host's surface may not be
/// named: `clax_surface::Reserved::of` Clax's own surface definitions,
/// which the caller has (`Reserved::of(&[])` stands for a Clax whose own
/// surface has no namespace). A pack whose `pack.json` or surface is
/// refused has none of its skills, agents or cases checked, and a pack
/// listed past `Settings::packs` (refused `too_many_packs`) is not
/// checked at all.
#[must_use]
pub fn check(
    files: &BTreeMap<String, Vec<u8>>,
    settings: &Settings,
    reserved: &Reserved,
) -> Report {
    check_read(files, &Disk::default(), settings, reserved)
}

/// What a reader of a clax's directory saw that a map of files cannot
/// hold: paths that are not regular files, and files it read only in
/// part, being larger than their limit ([`file_limit`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Disk {
    /// Paths from the clax's root, under `packs/`, of what is not a
    /// regular file (a symbolic link, a FIFO), not read: each is refused
    /// `unexpected_file` at step `B1`, and its pack has no hash.
    pub not_regular: BTreeSet<String>,
    /// Paths from the clax's root of files whose map entry holds only
    /// their first bytes, with each one's whole size, which a refusal of
    /// its size (`B4`) says.
    pub cut: BTreeMap<String, u64>,
}

/// [`check`], over files read from a directory: `disk` says what the
/// reader could not put in `files`.
#[must_use]
pub fn check_read(
    files: &BTreeMap<String, Vec<u8>>,
    disk: &Disk,
    settings: &Settings,
    reserved: &Reserved,
) -> Report {
    let mut clax_refusals: Vec<Refusal> = Vec::new();

    // A: the clax.
    let listing = match listing(files.get(CLAX_JSON), settings) {
        Ok(listing) => listing,
        Err(fail) => {
            return finish(vec![fail.of(CLAX_JSON)], Vec::new(), Vec::new(), settings);
        }
    };
    let names = listing.names;
    let (fail, keep) = listed(&names, settings);
    // A2 and A3 say more than Clax's reader, which refuses the same; any
    // other reason it refuses the file is A1's.
    let fail = match (fail, listing.refused) {
        (Some(f), _) if f.step < Step::A6 => Some(f),
        (_, Some(why)) => Some(at(
            Step::A1,
            Code::InvalidField,
            "",
            format!("a publish refuses `clax.json`: {why}"),
        )),
        (f, None) => f,
    };
    if let Some(fail) = fail {
        clax_refusals.push(fail.of(CLAX_JSON));
    }
    let listed_all: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    let listed_ok: BTreeSet<String> = keep.iter().cloned().collect();

    let prefix = format!("{PACKS_DIR}/");
    let mut dirs: BTreeMap<String, Files> = BTreeMap::new();
    // Paths that are not regular files: refused where they are.
    let not_regular = |why_path: &str| {
        Fail::new(
            Step::B1,
            Code::UnexpectedFile,
            Place::Whole,
            "a symbolic link, or another file that is not a regular file: a pack holds regular files only",
        )
        .of(why_path.to_string())
    };
    let mut odd: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut odd_dirs: BTreeSet<String> = BTreeSet::new();
    for path in &disk.not_regular {
        match path.strip_prefix(&prefix).map(|r| r.split_once('/')) {
            Some(Some((dir, rel))) => {
                odd.entry(dir.to_string())
                    .or_default()
                    .insert(rel.to_string());
                dirs.entry(dir.to_string()).or_default();
            }
            Some(None) => {
                odd_dirs.insert(path[prefix.len()..].to_string());
                clax_refusals.push(not_regular(path));
            }
            None => clax_refusals.push(not_regular(path)),
        }
    }
    for (path, bytes) in files.range(prefix.clone()..) {
        let Some(rest) = path.strip_prefix(&prefix) else {
            break;
        };
        match rest.split_once('/') {
            Some((dir, rel)) => {
                dirs.entry(dir.to_string())
                    .or_default()
                    .insert(rel.to_string(), bytes.clone());
            }
            None => clax_refusals.push(
                Fail::new(
                    Step::B1,
                    Code::UnexpectedFile,
                    Place::Whole,
                    "`packs/` holds one directory for each pack, and no file",
                )
                .of(path.clone()),
            ),
        }
    }
    for name in &keep {
        if !dirs.contains_key(name) && !odd_dirs.contains(name) {
            clax_refusals.push(
                Fail::new(
                    Step::A4,
                    Code::MissingPack,
                    Place::Whole,
                    format!("`clax.json` lists the pack `{name}`, and there is no directory `packs/{name}/` holding a file: a directory with no file is not part of a clax's packs"),
                )
                .of(format!("{PACKS_DIR}/{name}")),
            );
        }
    }
    for dir in dirs.keys() {
        if !listed_all.contains(dir.as_str()) {
            clax_refusals.push(
                Fail::new(
                    Step::A5,
                    Code::UnlistedPack,
                    Place::Whole,
                    format!(
                        "`packs/{}/` is not listed in `clax.json`'s `bot.packs`: list it, or remove it",
                        quoted(dir)
                    ),
                )
                .of(format!("{PACKS_DIR}/{dir}")),
            );
        }
    }

    // B and C1 to C12, pack by pack: only the packs within the limit,
    // the rest being refused at A6 and left unchecked.
    let mut work: Vec<Work> = Vec::new();
    for name in keep.into_iter().take(settings.packs) {
        let Some(pack_files) = dirs.remove(&name) else {
            continue;
        };
        let mut w = Work {
            pack: Pack {
                name,
                files: pack_files,
                manifest: None,
                surface: None,
                answerers: None,
                library: None,
                skills: BTreeMap::new(),
                agents: BTreeMap::new(),
                cases: BTreeMap::new(),
            },
            roles: BTreeMap::new(),
            refused: BTreeSet::new(),
            refusals: Vec::new(),
        };
        for rel in odd.remove(&w.pack.name).unwrap_or_default() {
            let file = format!("{PACKS_DIR}/{}/{rel}", w.pack.name);
            let mut fail = not_regular(&file);
            fail.file = file;
            if w.refused.insert(rel) {
                w.refusals.push(fail);
            }
        }
        let cut: BTreeMap<String, u64> = disk
            .cut
            .iter()
            .filter_map(|(p, n)| {
                p.strip_prefix(&format!("{PACKS_DIR}/{}/", w.pack.name))
                    .map(|r| (r.to_string(), *n))
            })
            .collect();
        files_stage(&mut w, settings, &cut);
        if let Some(text) = w.text("pack.json") {
            match manifest::read(text, settings, &listed_ok) {
                Ok(m) => w.pack.manifest = Some(m),
                Err(fail) => w.refuse("pack.json", fail),
            }
        }
        let version = w.pack.manifest.as_ref().map(|m| m.version);
        fixtures_stage(&mut w, version, settings, &cut);
        work.push(w);
    }

    // C13: dependencies that come back to where they started.
    let deps: BTreeMap<String, Vec<String>> = work
        .iter()
        .filter_map(|w| {
            let m = w.pack.manifest.as_ref()?;
            Some((w.pack.name.clone(), m.packs.keys().cloned().collect()))
        })
        .collect();
    for w in &mut work {
        if let Some(cycle) = cycle_through(&w.pack.name, &deps) {
            let next = cycle.get(1).cloned().unwrap_or_default();
            w.pack.manifest = None;
            w.refuse(
                "pack.json",
                at(
                    Step::C13,
                    Code::DependencyCycle,
                    &ptr("/needs/packs", &next),
                    format!(
                        "the packs depend on each other in a cycle: {}",
                        cycle.join(" → ")
                    ),
                ),
            );
        }
    }

    // C13: a chain of dependencies longer than a run places.
    for w in &mut work {
        if w.pack.manifest.is_none() {
            continue;
        }
        let chain = longest_chain(&w.pack.name, &deps);
        if chain.len() > crate::PLACE_LEVELS {
            w.pack.manifest = None;
            w.refuse(
                "pack.json",
                at(
                    Step::C13,
                    Code::DependencyTooDeep,
                    &ptr("/needs/packs", &chain[1]),
                    format!(
                        "a call of this pack's library can pass through {} libraries ({}), and a chain of calls passes through at most {}",
                        chain.len(),
                        chain.join(" → "),
                        crate::PLACE_LEVELS
                    ),
                ),
            );
        }
    }

    // D: each pack's surface, which C14 and C15 read of the packs
    // another depends on.
    for w in &mut work {
        let Some(text) = w.text("surface.d.ts") else {
            continue;
        };
        match read_surface(&w.pack.name, text, reserved, settings) {
            Ok(def) => w.pack.surface = Some(def),
            Err(fail) => w.refuse("surface.d.ts", fail),
        }
    }

    // C14 to C16: what `needs` names, against the other packs and
    // `clax.json`.
    let fails: Vec<Option<Fail>> = work
        .iter()
        .map(|w| {
            let m = w.pack.manifest.as_ref()?;
            needs_fail(m, &work, listing.db)
        })
        .collect();
    for (w, fail) in work.iter_mut().zip(fails) {
        if let Some(fail) = fail {
            w.pack.manifest = None;
            w.refuse("pack.json", fail);
        }
    }

    // E, then F to I, pack by pack.
    for w in &mut work {
        let (Some(version), Some(def)) = (
            w.pack.manifest.as_ref().map(|m| m.version),
            w.pack.surface.clone(),
        ) else {
            continue;
        };
        let Some(answerers) = answerers_stage(w, &def) else {
            continue;
        };
        if let Some(op) = content_result(&def, &answerers) {
            // A pack whose surface is refused has none of its entries
            // checked.
            w.refuse(
                "surface.d.ts",
                Fail::new(
                    Step::E9,
                    Code::LibraryContent,
                    Place::Whole,
                    format!(
                        "the library answers `{op}`, whose result holds a `Content` or an `Image`, which a library cannot make: let the page answer it (`page`), or return no `Content`"
                    ),
                ),
            );
            w.pack.answerers = Some(answerers);
            continue;
        }
        let answers = Answers {
            def: &def,
            answerers: &answerers,
        };
        entries_stage(w, version, settings, &answers);
        w.pack.answerers = Some(answerers);
    }

    // The hashes, each pack after the packs it depends on: a pack that
    // passed every check is valid once every pack it depends on is.
    let mut hashes: BTreeMap<String, PackHash> = BTreeMap::new();
    let mut valid: BTreeMap<String, ValidPack> = BTreeMap::new();
    loop {
        let mut more = false;
        for w in &work {
            if hashes.contains_key(&w.pack.name) || !w.refusals.is_empty() {
                continue;
            }
            let (Some(m), Some(def), Some(answerers)) =
                (&w.pack.manifest, &w.pack.surface, &w.pack.answerers)
            else {
                continue;
            };
            let mut on = BTreeMap::new();
            if !m.packs.keys().all(|d| {
                hashes
                    .get(d)
                    .map(|h| on.insert(d.clone(), h.clone()))
                    .is_some()
            }) {
                continue;
            }
            let h = pack_hash(&w.pack.files, &on);
            hashes.insert(w.pack.name.clone(), h.clone());
            valid.insert(
                w.pack.name.clone(),
                ValidPack {
                    name: w.pack.name.clone(),
                    files: w.pack.files.clone(),
                    manifest: m.clone(),
                    surface: def.clone(),
                    answerers: answerers.clone(),
                    library: w.pack.library.clone(),
                    skills: w.pack.skills.clone(),
                    agents: w.pack.agents.clone(),
                    cases: w.pack.cases.clone(),
                    hash: h,
                },
            );
            more = true;
        }
        if !more {
            break;
        }
    }

    // C17: a pack that passed its own checks is refused with the first
    // pack it depends on that is not valid.
    for w in &mut work {
        if hashes.contains_key(&w.pack.name) || !w.refusals.is_empty() {
            continue;
        }
        let dep = w
            .pack
            .manifest
            .as_ref()
            .and_then(|m| m.packs.keys().find(|d| !hashes.contains_key(*d)).cloned());
        if let Some(dep) = dep {
            w.refuse(
                "pack.json",
                at(
                    Step::C17,
                    Code::DependencyRefused,
                    &ptr("/needs/packs", &dep),
                    format!(
                        "the pack `{dep}`, which this one depends on, is refused: a pack is valid only with every pack it depends on"
                    ),
                ),
            );
        }
    }

    let mut packs = Vec::with_capacity(work.len());
    let mut in_order = Vec::new();
    let mut refusals = clax_refusals;
    refusals.sort_by(|a, b| (a.step, &a.file).cmp(&(b.step, &b.file)));
    for mut w in work {
        w.refusals
            .sort_by(|a, b| (a.step, &a.file).cmp(&(b.step, &b.file)));
        refusals.append(&mut w.refusals);
        if let Some(v) = valid.remove(&w.pack.name) {
            in_order.push(v);
        }
        packs.push(w.pack);
    }
    finish(refusals, packs, in_order, settings)
}

/// The first refusal of a manifest's `needs` against the clax (steps
/// `C14` to `C16`): an operation another pack does not have, one its
/// page answers, and documents reached without the `db` capability. A
/// pack depended on whose surface was not read is not checked against.
fn needs_fail(m: &Manifest, work: &[Work], db: Option<bool>) -> Option<Fail> {
    let other = |name: &str| work.iter().find(|w| w.pack.name == name);
    let mut c15 = None;
    for (dep, ops) in &m.packs {
        let Some(def) = other(dep).and_then(|w| w.pack.surface.as_ref()) else {
            continue;
        };
        let answerers = other(dep)
            .and_then(|w| w.pack.manifest.as_ref())
            .map(|dm| Answerers::of(def, &dm.page));
        for (i, op) in ops.iter().enumerate() {
            let here = idx(&ptr("/needs/packs", dep), i);
            if def.operation(&format!("{dep}.{op}")).is_none() {
                return Some(at(
                    Step::C14,
                    Code::UnknownOperation,
                    &here,
                    format!("the pack `{dep}` has no operation `{}`", quoted(op)),
                ));
            }
            if c15.is_none() && answerers.as_ref().is_some_and(|a| !a.library_answers(op)) {
                c15 = Some(at(
                    Step::C15,
                    Code::NotLibraryOperation,
                    &here,
                    format!(
                        "`{dep}.{op}` is answered by `{dep}`'s open page, not its library: a library calls another pack's library only, since a library never waits"
                    ),
                ));
            }
        }
    }
    if c15.is_some() {
        return c15;
    }
    if db == Some(false) && (!m.read.is_empty() || !m.write.is_empty()) {
        return Some(at(
            Step::C16,
            Code::MissingCapability,
            "/needs/db",
            "`needs.db` names collections, and `clax.json` declares no `db` capability, without which the clax's site reaches no document: declare it (`\"capabilities\": {\"db\": {}}`)",
        ));
    }
    None
}

/// Who answers each operation (steps `E1` to `E8`): the manifest's
/// `page` against the surface, then `lib.js` against the operations the
/// library answers. `None` when `page` is refused, and so who answers is
/// not known.
fn answerers_stage(w: &mut Work, def: &Definition) -> Option<Answerers> {
    let page = w.pack.manifest.as_ref()?.page.clone();
    if let Err(fail) = check_page(def, &page) {
        w.pack.manifest = None;
        w.refuse("pack.json", fail);
        return None;
    }
    let answerers = Answerers::of(def, &page);
    let has_file = w.pack.files.contains_key("lib.js");
    if answerers.library.is_empty() {
        if has_file {
            w.refuse(
                "lib.js",
                Fail::new(
                    Step::E4,
                    Code::UnexpectedFile,
                    Place::Whole,
                    "the page answers every operation of the surface, so the pack has no library: remove `lib.js`",
                ),
            );
        }
        return Some(answerers);
    }
    if !has_file {
        let ops: Vec<String> = answerers
            .library
            .iter()
            .map(|o| format!("`{}.{o}`", def.name()))
            .collect();
        w.refuse(
            "lib.js",
            Fail::new(
                Step::E3,
                Code::MissingFile,
                Place::Whole,
                format!(
                    "the library answers {}, and the pack has no `lib.js`",
                    ops.join(", ")
                ),
            ),
        );
        return Some(answerers);
    }
    let Some(text) = w.text("lib.js") else {
        return Some(answerers);
    };
    let library = match read_library(text) {
        Ok(library) => library,
        Err(fail) => {
            w.refuse("lib.js", fail);
            return Some(answerers);
        }
    };
    // E7, then E8.
    let missing: Vec<&String> = answerers
        .library
        .iter()
        .filter(|op| library.local(op).is_none())
        .collect();
    if let Some(first) = missing.first() {
        let all: Vec<String> = missing.iter().map(|o| format!("`{o}`")).collect();
        w.refuse(
            "lib.js",
            Fail::new(
                Step::E7,
                Code::MissingExport,
                Place::Whole,
                format!(
                    "the library answers `{}.{first}`, and `lib.js` exports no `{first}`: export each library operation under its name below the surface (missing: {})",
                    def.name(),
                    all.join(", ")
                ),
            ),
        );
        return Some(answerers);
    }
    let unexpected = library
        .exports()
        .iter()
        .filter(|(name, _)| !answerers.library_answers(name))
        .min_by_key(|(_, e)| e.line);
    if let Some((name, export)) = unexpected {
        let why = if answerers.page.contains(name) {
            format!(
                "`{}.{}` is answered by the open page",
                def.name(),
                quoted(name)
            )
        } else {
            format!(
                "the surface `{}` has no operation `{}`",
                def.name(),
                quoted(name)
            )
        };
        w.refuse(
            "lib.js",
            Fail::new(
                Step::E8,
                Code::UnexpectedExport,
                Place::Line(export.line),
                format!(
                    "`lib.js` exports `{}`, which names no library operation: {why}; a library exports its operations and nothing else",
                    quoted(name)
                ),
            ),
        );
        return Some(answerers);
    }
    w.pack.library = Some(library);
    Some(answerers)
}

/// The report of `refusals`, cut to the cap.
fn finish(
    mut refusals: Vec<Refusal>,
    packs: Vec<Pack>,
    valid: Vec<ValidPack>,
    settings: &Settings,
) -> Report {
    let mut unread = 0;
    if refusals.len() > settings.refusals {
        let rest = refusals.split_off(settings.refusals);
        unread = rest.iter().map(|r| &r.file).collect::<BTreeSet<_>>().len();
    }
    Report {
        refusals,
        unread,
        packs,
        valid,
    }
}

/// The checks of each file by itself (steps `B1` to `B6`). A fixture's
/// file waits for the pack's version ([`fixtures_stage`]).
fn files_stage(w: &mut Work, settings: &Settings, cut: &BTreeMap<String, u64>) {
    let paths: Vec<String> = w.pack.files.keys().cloned().collect();
    for rel in &paths {
        let role = match role(rel) {
            Ok(role) => role,
            Err(fail) => {
                w.refuse(rel, fail);
                continue;
            }
        };
        let fixture = role == Role::Fixture;
        w.roles.insert(rel.clone(), role);
        if !fixture {
            file_stage(w, rel, settings, cut);
        }
    }
    for fixed in ["pack.json", "surface.d.ts"] {
        if !w.pack.files.contains_key(fixed) {
            w.refuse(
                fixed,
                Fail::new(
                    Step::B2,
                    Code::MissingFile,
                    Place::Whole,
                    format!("a pack has a `{fixed}`, and this one has none"),
                ),
            );
        }
    }
}

/// The checks of the file at `rel` by itself that follow its place in the
/// layout (steps `B4` to `B6`).
fn file_stage(w: &mut Work, rel: &str, settings: &Settings, cut: &BTreeMap<String, u64>) {
    let Some(role) = w.roles.get(rel) else { return };
    let size = cut
        .get(rel)
        .copied()
        .unwrap_or(w.pack.files[rel].len() as u64);
    let max = limit(role, settings);
    if size > max as u64 {
        w.refuse(
            rel,
            Fail::new(
                Step::B4,
                Code::TooLarge,
                Place::Whole,
                too_large(usize::try_from(size).unwrap_or(usize::MAX), max),
            ),
        );
        return;
    }
    if let Err(fail) = text::text(&w.pack.files[rel]) {
        w.refuse(rel, fail);
    }
}

/// The files below `cases/fixtures/`, once the pack's version is read:
/// in a pack that names Pack API 1.1 or later, each is checked as any
/// file is (steps `B4` to `B6`); in one that names 1.0, or whose
/// `pack.json` is refused, each is in no place of the layout and is
/// refused at `B1`, as 1.0 refuses it.
fn fixtures_stage(
    w: &mut Work,
    version: Option<Version>,
    settings: &Settings,
    cut: &BTreeMap<String, u64>,
) {
    let fixtures: Vec<String> = w
        .roles
        .iter()
        .filter(|(_, r)| **r == Role::Fixture)
        .map(|(p, _)| p.clone())
        .collect();
    for rel in fixtures {
        if version.is_some_and(|v| v >= Version::V1_1) {
            file_stage(w, &rel, settings, cut);
        } else {
            w.roles.remove(&rel);
            w.refuse(
                &rel,
                Fail::new(Step::B1, Code::UnexpectedFile, Place::Whole, JSON_PLACE),
            );
        }
    }
}

/// The checks of the skills, agents and cases (steps `F` to `H`) and of
/// the files no entry names (step `I1`).
fn entries_stage(w: &mut Work, version: Version, settings: &Settings, surface: &dyn PackSurface) {
    let roles: Vec<(String, Role)> = w
        .roles
        .iter()
        .map(|(p, r)| (p.clone(), r.clone()))
        .collect();
    let mut named: BTreeSet<String> = BTreeSet::new();
    let (mut skills_whole, mut agents_whole, mut cases_whole) = (true, true, true);
    // The agents an eval may name: every agent file's name, with its
    // kind once read. `agents/` comes before `cases/` in the paths'
    // order, so every agent is read before any case.
    let mut agent_kinds: AgentKinds = roles
        .iter()
        .filter_map(|(_, r)| match r {
            Role::Agent(name) => Some((name.clone(), None)),
            _ => None,
        })
        .collect();
    let (mut skill_count, mut agent_count) = (0, 0);
    for (rel, role) in &roles {
        match role {
            Role::Skill(_) => skill_count += 1,
            Role::Agent(_) => agent_count += 1,
            _ => {}
        }
        let Some(text) = w.text(rel).map(str::to_string) else {
            match role {
                Role::Skill(_) => skills_whole = false,
                Role::Agent(_) => agents_whole = false,
                Role::Case(_) => cases_whole = false,
                _ => {}
            }
            continue;
        };
        match role {
            Role::Skill(name) => match read_skill(&text, version, settings, &w.pack.files, surface)
            {
                Ok(skill) => {
                    if let Text::File { path, .. } = &skill.text {
                        named.insert(path.clone());
                    }
                    w.pack.skills.insert(name.clone(), skill);
                }
                Err(fail) => {
                    skills_whole = false;
                    w.refuse(rel, fail);
                }
            },
            Role::Agent(name) => match read_agent(&text, version, settings, &w.pack.files, surface)
            {
                Ok(agent) => {
                    if let Text::File { path, .. } = &agent.words {
                        named.insert(path.clone());
                    }
                    agent_kinds.insert(name.clone(), Some(agent.kind.clone()));
                    w.pack.agents.insert(name.clone(), agent);
                }
                Err(fail) => {
                    agents_whole = false;
                    w.refuse(rel, fail);
                }
            },
            Role::Case(name) => {
                match read_case(
                    &text,
                    version,
                    settings,
                    &w.pack.files,
                    &agent_kinds,
                    surface,
                ) {
                    Ok(case) => {
                        if let Some(path) = case.eval().and_then(|e| e.fixture_file.as_ref()) {
                            named.insert(path.clone());
                        }
                        w.pack.cases.insert(name.clone(), case);
                    }
                    Err(fail) => {
                        cases_whole = false;
                        w.refuse(rel, fail);
                    }
                }
            }
            _ => {}
        }
    }
    for (dir, count, max, step, code) in [
        (
            "skills",
            skill_count,
            settings.skills,
            Step::F11,
            Code::TooManySkills,
        ),
        (
            "agents",
            agent_count,
            settings.agents,
            Step::G12,
            Code::TooManyAgents,
        ),
    ] {
        if count > max {
            w.refuse(
                dir,
                Fail::new(
                    step,
                    code,
                    Place::Whole,
                    format!("the pack has {count} {dir}, and the limit is {max}"),
                ),
            );
        }
    }
    // I1. A text file, or a fixture's, is known to be named by no entry
    // only when every entry of its directory was read.
    for (rel, role) in &roles {
        if *role == Role::Fixture {
            if cases_whole && !named.contains(rel) && !w.refused.contains(rel) {
                w.refuse(
                    rel,
                    Fail::new(
                        Step::I1,
                        Code::UnexpectedFile,
                        Place::Whole,
                        "no eval of `cases/` names this fixture in its `fixture`",
                    ),
                );
            }
            continue;
        }
        let Role::Text(dir) = role else { continue };
        let unnamed = match *dir {
            "skills" => skills_whole && !named.contains(rel),
            "agents" => agents_whole && !named.contains(rel),
            _ => true,
        };
        if unnamed && !w.refused.contains(rel) {
            let why = if *dir == "cases" {
                "`cases/` holds cases only: a case names no file".to_string()
            } else {
                format!("no entry of `{dir}/` names this file")
            };
            w.refuse(
                rel,
                Fail::new(Step::I1, Code::UnexpectedFile, Place::Whole, why),
            );
        }
    }
}

/// The longest chain of `deps` from `start`, `start` first, cut at one
/// pack more than a run places ([`crate::PLACE_LEVELS`]), all that step
/// `C13` needs to know: the first found, taking each pack's dependencies
/// in the byte order of their names. A pack already on the chain (a
/// cycle, refused on its own) is not walked again, and no path is walked
/// past the cut, so the walk visits at most `n` to the power of the cut
/// paths over `n` packs.
fn longest_chain(start: &str, deps: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    const CUT: usize = crate::PLACE_LEVELS + 1;
    fn walk(at: &str, deps: &BTreeMap<String, Vec<String>>, on: &mut Vec<String>) -> Vec<String> {
        let mut best = Vec::new();
        on.push(at.to_string());
        if on.len() < CUT {
            for next in deps.get(at).into_iter().flatten() {
                if on.contains(next) {
                    continue;
                }
                let below = walk(next, deps, on);
                if below.len() > best.len() {
                    best = below;
                    if on.len() + best.len() >= CUT {
                        break;
                    }
                }
            }
        }
        on.pop();
        best.insert(0, at.to_string());
        best
    }
    walk(start, deps, &mut Vec::new())
}

/// The packs of a cycle of `deps` that starts and ends at `start`, in
/// order, when there is one: the first found, taking each pack's
/// dependencies in the byte order of their names.
fn cycle_through(start: &str, deps: &BTreeMap<String, Vec<String>>) -> Option<Vec<String>> {
    fn walk(
        at: &str,
        start: &str,
        deps: &BTreeMap<String, Vec<String>>,
        path: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        for next in deps.get(at).into_iter().flatten() {
            if next == start {
                path.push(next.clone());
                return true;
            }
            if seen.insert(next.clone()) {
                path.push(next.clone());
                if walk(next, start, deps, path, seen) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }
    let mut path = vec![start.to_string()];
    let mut seen = BTreeSet::new();
    walk(start, start, deps, &mut path, &mut seen).then_some(path)
}
