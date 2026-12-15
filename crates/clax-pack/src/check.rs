//! The check of a clax's packs, in the order of the Pack API reference's
//! section 9.

use crate::collection::covered;
use crate::doc::{self, array, at, idx, object, ptr, string};
use crate::hash::{PackHash, pack_hash};
use crate::library::{
    ENTRY, Library, PageModule, cycles, export_refused, is_module, reached, resolve_all,
    unknown_import,
};
use crate::manifest::{self, Manifest};
use crate::module::{Module, read_module};
use crate::refusal::{Code, Fail, Place, Refusal, Step};
use crate::settings::Settings;
use crate::surface::{below, read_surface};
use crate::text::{self, bad_name, name_ok, path_ok};
use clax_core::db::Rules;
use clax_surface::json::quoted;
use clax_surface::{Definition, Reserved};
use std::collections::{BTreeMap, BTreeSet};

/// A pack's files, by path from its directory.
pub type Files = BTreeMap<String, Vec<u8>>;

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
    /// Its modules read without a refusal, by path from its directory.
    pub modules: BTreeMap<String, Module>,
    /// Its library, when every module passed every check.
    pub library: Option<Library>,
}

/// A pack that passed every check of section 9, and every pack it
/// depends on too: what the clax's page loads.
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
    /// Its library: `Some` exactly when the surface has an operation,
    /// and then `lib.js` exports exactly its operations.
    pub library: Option<Library>,
    /// Its hash (section 8), over the hashes of the packs it depends on.
    pub hash: PackHash,
}

impl ValidPack {
    /// The pack's operations, each by its name below the surface, in the
    /// surface's order.
    #[must_use]
    pub fn operations(&self) -> Vec<&str> {
        self.surface
            .operations()
            .map(|op| below(&self.surface, &op))
            .collect()
    }

    /// The operations the library answers, each by its name below the
    /// surface with the local name of the `async function` its export is
    /// bound to, in the surface's order.
    #[must_use]
    pub fn library_functions(&self) -> Vec<(&str, &str)> {
        let Some(library) = &self.library else {
            return Vec::new();
        };
        self.operations()
            .into_iter()
            .filter_map(|op| library.local(op).map(|local| (op, local)))
            .collect()
    }

    /// The module the clax's own page runs the library as (section 6.1,
    /// [`Library::page_module`]), when the pack has a library.
    #[must_use]
    pub fn page_module(&self) -> Option<PageModule> {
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
    /// The refusals, in the order of section 9: the clax's first, then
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
    /// A `.js` file: one of the pack's modules (section 5).
    Module,
}

/// What a pack's directory holds, as a message says it.
const LAYOUT: &str = "a pack's directory holds `pack.json`, `surface.d.ts` and its modules, `.js` files (`lib.js` and those it imports), and nothing else";

/// The role of the file at `rel` from a pack's directory (step `B1`).
fn role(rel: &str) -> Result<Role, Fail> {
    let unexpected = |why: &str| Fail::new(Step::B1, Code::UnexpectedFile, Place::Whole, why);
    if !path_ok(rel) {
        return Err(unexpected(
            "the path breaks a pack's path rules: segments of ASCII letters, digits, `_`, `-` and `.`, none starting with `.`, each at most 64 bytes, at most 8 below the pack",
        ));
    }
    match rel {
        "pack.json" => Ok(Role::Manifest),
        "surface.d.ts" => Ok(Role::Surface),
        _ if is_module(rel) => Ok(Role::Module),
        _ => Err(unexpected(LAYOUT)),
    }
}

/// The size limit of a file of `role`: the surface's own, and for every
/// other file what any file of a version is held to
/// ([`clax_core::publish::MAX_FILE_BYTES`]).
fn limit(role: &Role, settings: &Settings) -> usize {
    match role {
        Role::Surface => settings.surface_bytes,
        _ => usize::try_from(clax_core::publish::MAX_FILE_BYTES).unwrap_or(usize::MAX),
    }
}

/// The size limit of the file at `path` from the clax's root
/// (`packs/board/lib.js`), under `settings`: what step `B3` holds it to.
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

/// The message of step `B3`'s refusal of a file of `size` bytes over the
/// limit `max`.
#[must_use]
pub fn too_large(size: usize, max: usize) -> String {
    format!("the file is {size} bytes, and the limit is {max}")
}

/// What a check reads of `clax.json`.
#[derive(Default)]
struct Listing {
    /// The names `packs` lists, in its order.
    names: Vec<String>,
    /// Whether `capabilities` declares `db`, which a pack that reaches
    /// documents needs (step `C16`); `None` when a publish refuses the
    /// file, and so what it declares is not known.
    db: Option<bool>,
    /// Why a publish refuses the file, as `clax_core::manifest::parse` or
    /// `clax_core::capabilities::validate` says it, when it does: a
    /// refusal at `A1` unless a more precise one of `A2` or `A3` is made.
    refused: Option<String>,
}

/// The names `clax.json` lists in `packs`, in its order (step `A1`),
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
    if let Some(packs) = doc::get(root, "packs") {
        let items = array(packs, "/packs", Step::A1)?;
        names = items
            .iter()
            .enumerate()
            .map(|(i, n)| string(n, &idx("/packs", i), Step::A1).map(str::to_string))
            .collect::<Result<_, _>>()?;
    }
    // What a publish takes: Clax's own reader, and the capabilities'
    // validator, which decides what declares `db`.
    let (db, refused) = match clax_core::manifest::parse(bytes) {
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
                &idx("/packs", i),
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
        .find(|(_, n)| !name_ok(n))
        .map(|(i, n)| at(Step::A3, Code::InvalidName, &idx("/packs", i), bad_name(n)));
    let mut keep = Vec::new();
    let mut once = BTreeSet::new();
    for n in names {
        if name_ok(n) && once.insert(n.as_str()) {
            keep.push(n.clone());
        }
    }
    let count = seen.len();
    let many = (count > settings.packs).then(|| {
        at(
            Step::A6,
            Code::TooManyPacks,
            "/packs",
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
/// order of section 9. `reserved` is what a host's surface may not be
/// named: `clax_surface::Reserved::of` Clax's own surface definitions,
/// which the caller has (`Reserved::of(&[])` stands for a Clax whose own
/// surface has no namespace). A pack whose `pack.json` or surface is
/// refused has its modules read but not checked against them, and a pack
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
                        "`packs/{}/` is not listed in `clax.json`'s `packs`: list it, or remove it",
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
                modules: BTreeMap::new(),
                library: None,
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

    // C13: a chain of dependencies longer than one call may pass through.
    for w in &mut work {
        if w.pack.manifest.is_none() {
            continue;
        }
        let chain = longest_chain(&w.pack.name, &deps);
        if chain.len() > crate::MAX_CHAIN {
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
                        crate::MAX_CHAIN
                    ),
                ),
            );
        }
    }

    // D: each pack's surface, which C14 reads of the packs another
    // depends on.
    for w in &mut work {
        let Some(text) = w.text("surface.d.ts") else {
            continue;
        };
        match read_surface(&w.pack.name, text, reserved, settings) {
            Ok(def) => w.pack.surface = Some(def),
            Err(fail) => w.refuse("surface.d.ts", fail),
        }
    }

    // C14 and C15: what `needs` names, against the other packs and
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

    // E: each pack's modules, against its surface.
    for w in &mut work {
        modules_stage(w);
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
            let (Some(m), Some(def)) = (&w.pack.manifest, &w.pack.surface) else {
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
                    library: w.pack.library.clone(),
                    hash: h,
                },
            );
            more = true;
        }
        if !more {
            break;
        }
    }

    // C16: a pack that passed its own checks is refused with the first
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
                    Step::C16,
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
/// `C14` and `C15`): an operation another pack does not have, and
/// documents reached without the `db` capability. A pack depended on
/// whose surface was not read is not checked against.
fn needs_fail(m: &Manifest, work: &[Work], db: Option<bool>) -> Option<Fail> {
    let other = |name: &str| work.iter().find(|w| w.pack.name == name);
    for (dep, ops) in &m.packs {
        let Some(def) = other(dep).and_then(|w| w.pack.surface.as_ref()) else {
            continue;
        };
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
        }
    }
    if db == Some(false) && (!m.read.is_empty() || !m.write.is_empty()) {
        return Some(at(
            Step::C15,
            Code::MissingCapability,
            "/needs/db",
            "`needs.db` names collections, and `clax.json` declares no `db` capability, without which the clax's site reaches no document: declare it (`\"capabilities\": {\"db\": {}}`)",
        ));
    }
    None
}

/// The checks of a pack's modules (row `E` of section 9): each module
/// read (`E3`, `E4`), where its imports lead (`E5`, `E6`), cycles among
/// them (`E7`), modules `lib.js` does not reach (`E8`), and `lib.js`'s
/// exports against the surface (`E1`, `E2`, `E9`, `E10`). The pack gets
/// its [`Library`] when no module is refused.
fn modules_stage(w: &mut Work) {
    let paths: Vec<String> = w
        .roles
        .iter()
        .filter(|(p, r)| **r == Role::Module && !w.refused.contains(*p))
        .map(|(p, _)| p.clone())
        .collect();
    let all: BTreeSet<String> = w
        .roles
        .iter()
        .filter(|(_, r)| **r == Role::Module)
        .map(|(p, _)| p.clone())
        .collect();
    let def = w.pack.surface.clone();
    let ops: Vec<String> = def
        .as_ref()
        .map(|d| d.operations().map(|op| below(d, &op).to_string()).collect())
        .unwrap_or_default();

    // E1 and E2: `lib.js` is there exactly when the surface has an
    // operation, once the surface is read.
    if let Some(def) = &def {
        let has_entry = w.pack.files.contains_key(ENTRY);
        if ops.is_empty() && has_entry {
            w.refuse(
                ENTRY,
                Fail::new(
                    Step::E2,
                    Code::UnexpectedFile,
                    Place::Whole,
                    "the surface has no operation, so the pack has no library: remove `lib.js`",
                ),
            );
        } else if !ops.is_empty() && !has_entry {
            let named: Vec<String> = ops
                .iter()
                .map(|o| format!("`{}.{o}`", def.name()))
                .collect();
            w.refuse(
                ENTRY,
                Fail::new(
                    Step::E1,
                    Code::MissingFile,
                    Place::Whole,
                    format!(
                        "the library answers {}, and the pack has no `lib.js`",
                        named.join(", ")
                    ),
                ),
            );
        }
    }

    // E3 and E4: each module by itself, then what its place lets it
    // export.
    let mut read: BTreeMap<String, Module> = BTreeMap::new();
    for path in &paths {
        let Some(text) = w.text(path).map(str::to_string) else {
            continue;
        };
        match read_module(&text) {
            Err(fail) => w.refuse(path, fail),
            Ok(module) => {
                let refused = module
                    .exports()
                    .iter()
                    .filter_map(|(name, e)| export_refused(path, name, e).map(|m| (e.line, m)))
                    .min_by_key(|(line, _)| *line);
                match refused {
                    Some((line, message)) => w.refuse(
                        path,
                        Fail::new(
                            Step::E4,
                            Code::LibraryModule,
                            Place::Line(line),
                            format!("the module uses syntax a pack's module may not: {message}"),
                        ),
                    ),
                    None => {
                        read.insert(path.clone(), module);
                    }
                }
            }
        }
    }

    // E5 and E6: where each module's imports lead, and the names they
    // take.
    let mut edges: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, module) in &read {
        match resolve_all(path, module, &all) {
            Err(fail) => w.refuse(path, fail),
            Ok(to) => {
                edges.insert(path.clone(), to);
            }
        }
    }
    let mut unknown: Vec<(String, Fail)> = Vec::new();
    for (path, to) in &edges {
        if let Some(fail) = unknown_import(&read[path], to, &read) {
            unknown.push((path.clone(), fail));
        }
    }
    for (path, fail) in unknown {
        edges.remove(&path);
        w.refuse(&path, fail);
    }

    // E7: modules that import each other in a cycle, refused at the
    // import that closes it.
    for (path, (i, cycle)) in cycles(&edges) {
        let line = read[&path].imports()[i].line;
        w.refuse(
            &path,
            Fail::new(
                Step::E7,
                Code::ModuleCycle,
                Place::Line(line),
                format!(
                    "the modules import each other in a cycle: {}; a module runs after every module it imports, so none may import itself through others",
                    cycle.join(" → ")
                ),
            ),
        );
    }

    // E8: a module `lib.js` does not reach. Known only once every module
    // was read and its imports followed.
    let whole = all.iter().all(|p| edges.contains_key(p));
    if whole {
        let reach = reached(&edges);
        for path in &all {
            if !reach.contains(path) {
                let why = if w.pack.files.contains_key(ENTRY) {
                    "`lib.js` does not import this module, directly or through others: remove it, or import it"
                } else {
                    "the pack has no `lib.js`, so no module of it runs: remove it"
                };
                w.refuse(
                    path,
                    Fail::new(Step::E8, Code::UnusedModule, Place::Whole, why),
                );
            }
        }
    }

    // E9 and E10: `lib.js`'s exports are the surface's operations.
    let Some(def) = def else {
        return;
    };
    if let Some(entry) = read.get(ENTRY)
        && !w.refused.contains(ENTRY)
    {
        let missing: Vec<&String> = ops.iter().filter(|op| entry.local(op).is_none()).collect();
        if let Some(first) = missing.first() {
            let all: Vec<String> = missing.iter().map(|o| format!("`{o}`")).collect();
            w.refuse(
                ENTRY,
                Fail::new(
                    Step::E9,
                    Code::MissingExport,
                    Place::Whole,
                    format!(
                        "the library answers `{}.{first}`, and `lib.js` exports no `{first}`: export each operation under its name below the surface (missing: {})",
                        def.name(),
                        all.join(", ")
                    ),
                ),
            );
        } else if let Some((name, export)) = entry
            .exports()
            .iter()
            .filter(|(name, _)| !ops.contains(name))
            .min_by_key(|(_, e)| e.line)
        {
            w.refuse(
                ENTRY,
                Fail::new(
                    Step::E10,
                    Code::UnexpectedExport,
                    Place::Line(export.line),
                    format!(
                        "`lib.js` exports `{}`, which names no operation: the surface `{}` has no operation `{}`; `lib.js` exports its operations and nothing else",
                        quoted(name),
                        def.name(),
                        quoted(name)
                    ),
                ),
            );
        }
    }
    let clean = all.iter().all(|p| !w.refused.contains(p));
    if clean && read.contains_key(ENTRY) {
        w.pack.library = Some(Library::new(read.clone(), edges));
    }
    w.pack.modules = read;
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

/// The checks of each file by itself (steps `B1` to `B5`), and of the
/// pack's modules together (`B6`).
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
        w.roles.insert(rel.clone(), role);
        file_stage(w, rel, settings, cut);
    }
    let modules: Vec<&String> = w
        .roles
        .iter()
        .filter(|(_, r)| **r == Role::Module)
        .map(|(p, _)| p)
        .collect();
    let bytes: usize = modules.iter().map(|p| w.pack.files[*p].len()).sum();
    let whole = if modules.len() > settings.modules {
        Some((
            Code::TooManyModules,
            format!(
                "the pack holds {} modules, and the limit is {}",
                modules.len(),
                settings.modules
            ),
        ))
    } else if bytes > settings.library_bytes {
        Some((
            Code::TooLarge,
            format!(
                "the pack's modules hold {bytes} bytes together, and the limit is {}: the page loads them as one module",
                settings.library_bytes
            ),
        ))
    } else {
        None
    };
    if let Some((code, message)) = whole {
        // The modules are not read: each is refused with the pack.
        for p in modules.into_iter().cloned().collect::<Vec<_>>() {
            w.refused.insert(p);
        }
        let dir = format!("{PACKS_DIR}/{}", w.pack.name);
        w.refusals
            .push(Fail::new(Step::B6, code, Place::Whole, message).of(dir));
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
/// layout (steps `B3` to `B5`).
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
                Step::B3,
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

/// The longest chain of `deps` from `start`, `start` first, cut at one
/// pack more than one call may pass through ([`crate::MAX_CHAIN`]), all that step
/// `C13` needs to know: the first found, taking each pack's dependencies
/// in the byte order of their names. A pack already on the chain (a
/// cycle, refused on its own) is not walked again, and no path is walked
/// past the cut, so the walk visits at most `n` to the power of the cut
/// paths over `n` packs.
fn longest_chain(start: &str, deps: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    const CUT: usize = crate::MAX_CHAIN + 1;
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
