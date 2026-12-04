//! A native daemon's version check ([`clax_core::packs::VersionCheck`]):
//! the packs a version's `clax.json` lists, checked with `clax_pack::check`
//! (the Pack API reference, section 11) before the store records the
//! version, on every way a version is made (`clax_store::packs`).
//!
//! - A version whose packs pass is recorded with each pack's name, hash,
//!   Pack API version and `data`.
//! - A version with any refusal is refused `invalid_pack` (400), its error
//!   object carrying every refusal the check reports, in the reference's
//!   order: `refusals: [{file, place, code, message}]`, where `place` is
//!   the JSON Pointer of the value refused (`/needs/db/read/2`; `""` for the
//!   document), `line <n>` for a line, or `null` for the whole file; and
//!   `unread`, the files whose refusals it leaves out past the report's
//!   limit, when there are any.
//! - It reads `clax.json` and the files under `packs/`, nothing else, and
//!   only for a version that lists packs: the store does not call it for
//!   any other. A version whose packs' files are those of a version it
//!   passed before (by their SHA-256, which the store knows without
//!   reading them) is answered from a small cache, reading nothing.
//! - A file over its size limit (`clax_pack::file_limit`, step `B4`), by
//!   the size the store recorded, is refused `too_large` before any file
//!   is read; the version's refusal then names those files alone.
//! - The validation runs on the runtime's blocking pool
//!   (`clax_rt::spawn_blocking`) when it is called on a runtime's thread,
//!   so it never holds an async worker; on a store worker's thread,
//!   already one that may block, it runs in place. A Worker has no
//!   blocking pool: there it runs in place.
//! - The limits are `clax_pack::Settings::default()`; a pack's surface may
//!   take no name of Clax's own (`Reserved::of` ClaxBot's surface).
//!
//! - With each pack it passes, what a run needs of it
//!   ([`VersionCheck::for_runs`], [`for_runs_of`]): the hashes of the
//!   packs it depends on, every operation its library defines (what a
//!   thread run that binds it is given) and its files but `cases/`. The
//!   store records them with the version.
//!
//! - Then, with [`PackCheck::with_tests`], each pack's cases
//!   ([`crate::pack_tests`]): a version is recorded only when every pack
//!   it carries passes them, else refused `tests_failed` or
//!   `tests_inconclusive`. A cached answer of the static checks still asks
//!   the tests, which answer from their recorded results.
//!
//! Every native daemon, local or hosted, installs it ([`install`]); the
//! Worker installs it too, with its own sandbox's tests
//! (`crates/clax-worker`, `install_pack_check`). A store with no check
//! refuses a version that lists packs (`packs_unavailable`).

use crate::pack_tests::Tests;
use clax_core::model::FileMeta;
use clax_core::packs::{
    CODE_INVALID_PACK, PackForRuns, PackRefused, VersionCheck, VersionPack, VersionTree,
};
use clax_core::{CoreError, Result};
use clax_pack::{
    CLAX_JSON, Code, PACKS_DIR, Place, Refusal, Report, Settings, Step, file_limit, too_large,
};
use clax_store::Store;
use clax_surface::Reserved;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

/// How many checked sets of pack files [`PackCheck`] keeps the answer of,
/// and how many versions' [`PagePack`]s [`page_packs`] keeps: as many as
/// the hub keeps checked definitions of no held registration ready
/// (`clax_bot::bot_surfaces::HubLimits::definitions`), the same kind of
/// memo of checked definitions.
#[must_use]
pub fn cached() -> usize {
    clax_bot::bot_surfaces::HubLimits::default().definitions
}

/// A set of files' key ([`files_key`]), the packs answered for it and
/// what a run needs of each.
type Passed = (String, Vec<VersionPack>, Vec<PackForRuns>);

/// The check of a version's packs against the Pack API (see the [module
/// docs](self)).
pub struct PackCheck {
    settings: Settings,
    reserved: Reserved,
    /// The packs answered for a set of files, and what a run needs of
    /// each, by [`files_key`], newest last.
    passed: Mutex<VecDeque<Passed>>,
    /// The packs' tests, after the static checks; `None` checks the files
    /// alone.
    tests: Option<Tests>,
}

impl PackCheck {
    /// A check under `settings`, refusing a pack whose surface takes a name
    /// of `reserved`, running no test.
    #[must_use]
    pub fn new(settings: Settings, reserved: Reserved) -> PackCheck {
        PackCheck {
            settings,
            reserved,
            passed: Mutex::new(VecDeque::new()),
            tests: None,
        }
    }

    /// This check, with the packs' tests ([`Tests`]) after its static
    /// checks.
    #[must_use]
    pub fn with_tests(mut self, tests: Tests) -> PackCheck {
        self.tests = Some(tests);
        self
    }

    /// The check a daemon installs: the reference's default limits, and
    /// the names Clax's own surface takes.
    #[must_use]
    pub fn for_daemon() -> PackCheck {
        PackCheck::new(
            Settings::default(),
            Reserved::of(&[clax_bot::api::definition()]),
        )
    }

    fn cached(&self, key: &str) -> Option<(Vec<VersionPack>, Vec<PackForRuns>)> {
        let passed = self.passed.lock().unwrap();
        passed
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, packs, for_runs)| (packs.clone(), for_runs.clone()))
    }

    fn keep(&self, key: String, packs: &[VersionPack], for_runs: &[PackForRuns]) {
        let mut passed = self.passed.lock().unwrap();
        passed.retain(|(k, _, _)| *k != key);
        if passed.len() >= cached() {
            passed.pop_front();
        }
        passed.push_back((key, packs.to_vec(), for_runs.to_vec()));
    }
}

/// Installs a daemon's checks on `state`'s store, local or hosted alike:
/// [`PackCheck::for_daemon`] with the packs' tests ([`Tests::for_daemon`]),
/// and the check of every document write of its artifacts' stores for the
/// variants ([`crate::variants::check`]).
pub fn install(state: &clax_http::state::AppState) {
    let check = PackCheck::for_daemon().with_tests(Tests::for_daemon(state));
    state.store.set_version_check(Arc::new(check));
    state.store.set_doc_check(crate::variants::check());
    // A version whose packs have cases to run is proposed as a candidate,
    // checked on the runtime and accepted or refused there.
    let _ = crate::candidates::install(state);
}

/// Whether the check reads the file at `path`: `clax.json` and what is
/// under `packs/`.
fn read_by_check(path: &str) -> bool {
    path == CLAX_JSON
        || path
            .strip_prefix(PACKS_DIR)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The key of the files `paths` of `files`: the SHA-256 of a line for each,
/// its path and its SHA-256; `None` when one's SHA-256 is not known.
fn files_key(files: &BTreeMap<String, FileMeta>, paths: &[&String]) -> Option<String> {
    let mut listing = String::new();
    for path in paths {
        let sha = files.get(*path)?.sha256.as_deref()?;
        listing.push_str(&format!("{sha}  {path}\n"));
    }
    Some(clax_core::audit::sha256_hex(listing.as_bytes()))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl VersionCheck for PackCheck {
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Vec<VersionPack>> {
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let key = files_key(tree.files, &paths);
        let cached = key.as_deref().and_then(|k| self.cached(k));
        let (packs, valid) = match cached {
            Some((packs, _)) => (packs, None),
            None => {
                let (report, files) = self.validate(tree, &paths).await?;
                let packs = packs_of(&report);
                if let Some(key) = key {
                    self.keep(key, &packs, &for_runs_of(&report, &files));
                }
                (packs, Some(report.valid))
            }
        };
        if let Some(tests) = &self.tests {
            // The packs as the static checks read them, read again when
            // the answer came from the cache and a pack's cases must run.
            let valid = async move || match valid {
                Some(v) => Ok(v),
                None => Ok(self.validate(tree, &paths).await?.0.valid),
            };
            tests.check(tree, &packs, valid).await?;
        }
        Ok(packs)
    }

    async fn for_runs(
        &self,
        tree: &VersionTree<'_>,
        packs: &[VersionPack],
    ) -> Result<Vec<PackForRuns>> {
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let key = files_key(tree.files, &paths);
        let for_runs = match key.as_deref().and_then(|k| self.cached(k)) {
            Some((_, for_runs)) => for_runs,
            None => {
                let (report, files) = self.validate(tree, &paths).await?;
                for_runs_of(&report, &files)
            }
        };
        Ok(for_runs
            .into_iter()
            .filter(|b| packs.iter().any(|p| p.name == b.name))
            .collect())
    }

    fn tests_build(&self) -> Option<String> {
        self.tests.as_ref().map(Tests::build)
    }

    async fn due(&self, tree: &VersionTree<'_>) -> Result<clax_core::packs::Due> {
        let Some(tests) = &self.tests else {
            return Ok(clax_core::packs::Due::default());
        };
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let key = files_key(tree.files, &paths);
        let packs = match key.as_deref().and_then(|k| self.cached(k)) {
            Some((packs, _)) => packs,
            None => {
                let (report, files) = self.validate(tree, &paths).await?;
                let packs = packs_of(&report);
                if let Some(key) = key {
                    self.keep(key, &packs, &for_runs_of(&report, &files));
                }
                packs
            }
        };
        Ok(clax_core::packs::Due {
            packs: tests.due(tree, &packs)?,
            build: tests.build(),
        })
    }

    async fn run_cases(
        &self,
        tree: &VersionTree<'_>,
        pack: &str,
        started: chrono::DateTime<chrono::Utc>,
    ) -> Result<clax_core::packs::CasesRun> {
        let Some(tests) = &self.tests else {
            return Err(clax_core::packs::packs_unavailable());
        };
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let (report, _) = self.validate(tree, &paths).await?;
        let packs = packs_of(&report);
        let missing = || {
            CoreError::invalid(
                "internal",
                format!("the pack {pack} is not among the version's packs"),
            )
        };
        let p = packs.iter().find(|p| p.name == pack).ok_or_else(missing)?;
        let v = report
            .valid
            .iter()
            .find(|v| v.name == pack)
            .ok_or_else(missing)?;
        tests.run_one(tree, p, v, &report.valid, started).await
    }

    fn bindable(
        &self,
        artifact: &clax_core::ArtifactId,
        n: u32,
        pack: &VersionPack,
    ) -> Result<clax_core::packs::Bindable> {
        match &self.tests {
            Some(tests) => tests.bindable(artifact, n, pack),
            None => Ok(clax_core::packs::Bindable::Binds),
        }
    }
}

impl PackCheck {
    /// The packs' tests this check runs, when it runs them.
    #[must_use]
    pub fn tests(&self) -> Option<&Tests> {
        self.tests.as_ref()
    }

    /// The static checks' report on the files `paths` of `tree`, and those
    /// files as read; the version's refusal when they refuse a pack.
    async fn validate(
        &self,
        tree: &VersionTree<'_>,
        paths: &[&String],
    ) -> Result<(Report, BTreeMap<String, Vec<u8>>)> {
        let over: Vec<Refusal> = paths
            .iter()
            .filter_map(|path| {
                let max = file_limit(path, &self.settings)?;
                let size = usize::try_from(tree.files[*path].size).unwrap_or(usize::MAX);
                (size > max).then(|| Refusal {
                    step: Step::B4,
                    code: Code::TooLarge,
                    file: (*path).clone(),
                    at: Place::Whole,
                    message: too_large(size, max),
                })
            })
            .collect();
        if !over.is_empty() {
            let shown = over.len().min(self.settings.refusals);
            let report = Report {
                unread: over.len() - shown,
                refusals: over.into_iter().take(shown).collect(),
                packs: Vec::new(),
                valid: Vec::new(),
            };
            return Err(refused(&report));
        }
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for path in paths {
            if let Some(bytes) = tree.read(path).await? {
                files.insert((*path).clone(), bytes);
            }
        }
        let (settings, reserved) = (self.settings.clone(), self.reserved.clone());
        let validate = move || {
            let report = clax_pack::check(&files, &settings, &reserved);
            (report, files)
        };
        let (report, files) = if clax_rt::in_runtime() {
            clax_rt::spawn_blocking(validate)
                .await
                .map_err(|_| CoreError::TaskFailed)?
        } else {
            validate()
        };
        if !report.ok() {
            return Err(refused(&report));
        }
        Ok((report, files))
    }
}

/// What a run needs of each pack `report` passes, from `files` (by path
/// from the clax's root): the packs its library calls at the hash `report`
/// reads for each, every operation its library defines
/// ([`library_operations`]) and its files but `cases/` ([`pack_texts`]).
#[must_use]
pub fn for_runs_of(report: &Report, files: &BTreeMap<String, Vec<u8>>) -> Vec<PackForRuns> {
    report
        .valid
        .iter()
        .map(|pack| {
            let deps = pack
                .manifest
                .packs
                .keys()
                .filter_map(|dep| {
                    let p = report.valid.iter().find(|p| p.name == *dep)?;
                    Some((dep.clone(), p.hash.to_string()))
                })
                .collect();
            PackForRuns {
                name: pack.name.clone(),
                deps,
                operations: library_operations(pack),
                texts: pack_texts(&pack.name, files),
            }
        })
        .collect()
}

/// `pack.json`'s `needs` among a pack's `texts`, `{}` when it has none.
#[must_use]
pub fn needs_of(texts: &BTreeMap<String, String>) -> Value {
    texts
        .get("pack.json")
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .and_then(|m| m.get("needs").cloned())
        .unwrap_or_else(|| json!({}))
}

/// Every operation `pack`'s library defines, by its name below `clax`
/// (`<pack>.<op>`): what a thread run that binds the pack is given.
#[must_use]
pub fn library_operations(pack: &clax_pack::ValidPack) -> Vec<String> {
    pack.answerers
        .library
        .iter()
        .map(|op| format!("{}.{op}", pack.name))
        .collect()
}

/// The packs a passing `report` answers, as the store records them.
fn packs_of(report: &Report) -> Vec<VersionPack> {
    report
        .valid
        .iter()
        .map(|p| VersionPack {
            name: p.name.clone(),
            hash: p.hash.to_string(),
            clax_pack: p.manifest.version.to_string(),
            data: p.manifest.data,
        })
        .collect()
}

/// The refusal of a version whose packs `report` refuses (see the [module
/// docs](self)).
fn refused(report: &Report) -> CoreError {
    let refusals: Vec<Value> = report
        .refusals
        .iter()
        .map(|r| {
            let place = match &r.at {
                Place::Whole => Value::Null,
                Place::Line(n) => json!(format!("line {n}")),
                Place::Pointer(p) => json!(p),
            };
            json!({"file": r.file, "place": place, "code": r.code.as_str(), "message": r.message})
        })
        .collect();
    let n = report.refusals.len();
    let mut message = match report.refusals.first() {
        Some(first) if n == 1 => format!("a pack of this clax is refused: {first}"),
        Some(first) => format!("{n} refusals in the packs of this clax; the first: {first}"),
        None => "the packs of this clax are refused".to_string(),
    };
    if report.unread > 0 {
        message.push_str(&format!(
            " ({} more files have a refusal not listed)",
            report.unread
        ));
    }
    let mut detail = serde_json::Map::new();
    detail.insert("refusals".into(), Value::Array(refusals));
    if report.unread > 0 {
        detail.insert("unread".into(), json!(report.unread));
    }
    PackRefused {
        code: CODE_INVALID_PACK,
        message,
        detail,
    }
    .into()
}

/// A version's check: the daemon check's report and the files it read.
pub type Checked = (Report, BTreeMap<String, Vec<u8>>);

/// [`Checked`]s by the [`files_key`] of the files they were made of.
type CheckCache = VecDeque<(String, Arc<Checked>)>;

/// The [`Checked`] of a set of pack files, by [`files_key`], newest last:
/// the same files check the same, whatever artifact or version holds them.
static CHECKED: std::sync::LazyLock<Mutex<CheckCache>> =
    std::sync::LazyLock::new(|| Mutex::new(VecDeque::new()));

/// The daemon check's report over the `clax.json` and `packs/` files of
/// version `n` of `id`, and those files by path from the clax's root
/// (what `GET /api/artifacts/<id>/packs` reads). Made once for each set of
/// files (by their SHA-256) among the last [`cached`], as [`page_packs`]
/// is, the check run on the runtime's blocking pool.
///
/// # Errors
/// `NotFound` for a missing version; the content store's.
pub async fn check_version(st: &Store, id: &clax_core::ArtifactId, n: u32) -> Result<Arc<Checked>> {
    let v = st.get_version(id, n)?.ok_or(CoreError::NotFound)?;
    let paths: Vec<&String> = v.files.keys().filter(|p| read_by_check(p)).collect();
    let key = files_key(&v.files, &paths);
    let cache = |k: &str| {
        let kept = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|(x, _)| x == k).map(|(_, c)| c.clone())
    };
    if let Some(hit) = key.as_deref().and_then(cache) {
        return Ok(hit);
    }
    let mut files = BTreeMap::new();
    for path in paths {
        if let Some((bytes, _)) = st.read_file_async(id, n, path).await? {
            files.insert(path.clone(), bytes);
        }
    }
    let check = PackCheck::for_daemon();
    let made = move || {
        let report = clax_pack::check(&files, &check.settings, &check.reserved);
        (report, files)
    };
    let checked = Arc::new(if clax_rt::in_runtime() {
        clax_rt::spawn_blocking(made)
            .await
            .map_err(|_| CoreError::TaskFailed)?
    } else {
        made()
    });
    if let Some(key) = key {
        let mut kept = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|(k, _)| *k != key);
        if kept.len() >= cached() {
            kept.pop_front();
        }
        kept.push_back((key, checked.clone()));
    }
    Ok(checked)
}

/// A valid pack of a version as the clax's own page loads it (the Pack
/// API reference, 8.11; `crate::routes::packs`): what its descriptor
/// says and its library's page module.
#[derive(Clone, Debug)]
pub struct PagePack {
    pub name: String,
    /// The Pack API version it is written against.
    pub clax_pack: String,
    /// Its hash (the Pack API reference, section 10).
    pub hash: String,
    /// The version of the shape of what its library stores (9.4).
    pub data: u32,
    /// `pack.json`'s `needs`: `{db: {read, write}, packs}`.
    pub needs: Value,
    /// Its surface in the canonical manifest notation, as JSON.
    pub surface: Value,
    /// The operations its library answers, by name below the surface.
    pub library: Vec<String>,
    /// [`clax_pack::page_module`] of its library; `None` without one.
    pub module: Option<String>,
}

impl PagePack {
    fn of(p: &clax_pack::ValidPack) -> PagePack {
        let patterns = |ps: &[clax_pack::CollectionPattern]| {
            ps.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        PagePack {
            name: p.name.clone(),
            hash: p.hash.to_string(),
            clax_pack: p.manifest.version.to_string(),
            data: p.manifest.data,
            needs: json!({
                "db": {"read": patterns(&p.manifest.read), "write": patterns(&p.manifest.write)},
                "packs": p.manifest.packs,
            }),
            surface: serde_json::from_str(&clax_surface::canonical_manifest(&p.surface))
                .unwrap_or(Value::Null),
            library: p
                .library_functions()
                .into_iter()
                .map(|(op, _)| op.to_string())
                .collect(),
            module: p.page_module(),
        }
    }
}

/// [`PagePack`]s by the [`files_key`] of the files they were made of.
type PageCache = VecDeque<(String, Arc<Vec<PagePack>>)>;

/// The [`PagePack`]s made of a set of pack files, by [`files_key`],
/// newest last: the same files make the same packs, whatever artifact or
/// version holds them.
static PAGE_PACKS: std::sync::LazyLock<Mutex<PageCache>> =
    std::sync::LazyLock::new(|| Mutex::new(VecDeque::new()));

/// The valid packs version `n` of `id` carries, as its page loads them:
/// none for a version that carries none. A version's packs passed the
/// check before it was recorded, so each pack it carries is here. Made
/// once for each set of pack files (by their SHA-256) among the last
/// [`cached`], so a page's loads read and check nothing again; the
/// check runs on the runtime's blocking pool (`clax_rt::spawn_blocking`).
///
/// # Errors
/// `NotFound` for a missing version; the content store's.
pub async fn page_packs(
    st: &Store,
    id: &clax_core::ArtifactId,
    n: u32,
) -> Result<Arc<Vec<PagePack>>> {
    let v = st.get_version(id, n)?.ok_or(CoreError::NotFound)?;
    if st.version_packs(id, n)?.is_empty() {
        return Ok(Arc::new(Vec::new()));
    }
    let paths: Vec<&String> = v.files.keys().filter(|p| read_by_check(p)).collect();
    let key = files_key(&v.files, &paths);
    let cache = |k: &str| {
        let kept = PAGE_PACKS.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().find(|(x, _)| x == k).map(|(_, p)| p.clone())
    };
    if let Some(hit) = key.as_deref().and_then(cache) {
        return Ok(hit);
    }
    let mut files = BTreeMap::new();
    for path in paths {
        if let Some((bytes, _)) = st.read_file_async(id, n, path).await? {
            files.insert(path.clone(), bytes);
        }
    }
    let check = PackCheck::for_daemon();
    let made = move || {
        let report = clax_pack::check(&files, &check.settings, &check.reserved);
        report.valid.iter().map(PagePack::of).collect::<Vec<_>>()
    };
    let packs = Arc::new(if clax_rt::in_runtime() {
        clax_rt::spawn_blocking(made)
            .await
            .map_err(|_| CoreError::TaskFailed)?
    } else {
        made()
    });
    if let Some(key) = key {
        let mut kept = PAGE_PACKS.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|(k, _)| *k != key);
        if kept.len() >= cached() {
            kept.pop_front();
        }
        kept.push_back((key, packs.clone()));
    }
    Ok(packs)
}

/// The texts of the pack `name` a run reads, from `files` (by path from
/// the clax's root): every file of its directory but its `cases/`, by path
/// from the pack's directory. A pack's files passed the check, so each is
/// UTF-8 within the validator's limit for its place.
#[must_use]
pub fn pack_texts(name: &str, files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    let prefix = format!("{PACKS_DIR}/{name}/");
    files
        .iter()
        .filter_map(|(path, bytes)| {
            let rel = path.strip_prefix(&prefix)?;
            if rel.starts_with("cases/") {
                return None;
            }
            Some((rel.to_string(), String::from_utf8_lossy(bytes).into_owned()))
        })
        .collect()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
