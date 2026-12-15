//! A clax's packs on the server: the version check every version that
//! lists packs passes ([`clax_core::packs::VersionCheck`]), and a pack of
//! a version as the clax's own page loads it ([`page_pack`]).
//!
//! The check is the packs' static checks, `clax_pack::check` (the Pack
//! API reference, `docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md`,
//! section 9), run before the store records the version, on every way a
//! version is made (`clax_store::packs`):
//!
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
//!   reading them) is passed from a small cache, reading nothing.
//! - A file over its size limit (`clax_pack::file_limit`, step `B3`), by
//!   the size the store recorded, is refused `too_large` before any file
//!   is read; the version's refusal then names those files alone.
//! - The validation runs on the runtime's blocking pool
//!   (`clax_rt::spawn_blocking`) when it is called on a runtime's thread,
//!   so it never holds an async worker; on a store worker's thread,
//!   already one that may block, it runs in place.
//! - The limits are `clax_pack::Settings::default()`; a pack's surface may
//!   take no name of Clax's own (`Reserved::of` Clax's own surface).
//!
//! Every Clax, a native daemon, local or hosted, and the hosted Worker,
//! installs it ([`install`]); a store with no check refuses a version that
//! lists packs (`packs_unavailable`). Nothing is recorded beside the
//! version: a pack is its files, which [`page_pack`] reads and checks
//! again, once for each set of files.

use clax_core::model::FileMeta;
use clax_core::packs::{CODE_INVALID_PACK, PackRefused, TreeRead, VersionCheck, VersionTree};
use clax_core::{ArtifactId, CoreError, Result};
use clax_pack::{
    CLAX_JSON, Code, PACKS_DIR, Place, Refusal, Report, Settings, Step, file_limit, too_large,
};
use clax_store::Store;
use clax_surface::Reserved;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

/// How many checked sets of pack files [`PackCheck`] and
/// [`check_version`] keep: as many checked surface definitions as the
/// server keeps ready elsewhere (`clax_bot::bot_surfaces::HubLimits::definitions`),
/// the same kind of memo.
#[must_use]
pub fn cached() -> usize {
    clax_bot::bot_surfaces::HubLimits::default().definitions
}

/// The check of a version's packs against the Pack API (see the [module
/// docs](self)).
pub struct PackCheck {
    settings: Settings,
    reserved: Reserved,
    /// The [`files_key`]s of the sets of files it passed, newest last.
    passed: Mutex<VecDeque<String>>,
}

impl PackCheck {
    /// A check under `settings`, refusing a pack whose surface takes a name
    /// of `reserved`.
    #[must_use]
    pub fn new(settings: Settings, reserved: Reserved) -> PackCheck {
        PackCheck {
            settings,
            reserved,
            passed: Mutex::new(VecDeque::new()),
        }
    }

    /// The check a Clax installs: the reference's default limits, and the
    /// names Clax's own surface takes.
    #[must_use]
    pub fn for_daemon() -> PackCheck {
        PackCheck::new(
            Settings::default(),
            Reserved::of(&[clax_bot::api::definition()]),
        )
    }

    fn was_passed(&self, key: &str) -> bool {
        let passed = self.passed.lock().unwrap_or_else(|e| e.into_inner());
        passed.iter().any(|k| k == key)
    }

    fn keep(&self, key: String) {
        let mut passed = self.passed.lock().unwrap_or_else(|e| e.into_inner());
        passed.retain(|k| *k != key);
        if passed.len() >= cached() {
            passed.pop_front();
        }
        passed.push_back(key);
    }

    /// The static checks' report on the `clax.json` and `packs/` files of
    /// `files` (as a version lists them), read through `reader`, and those
    /// files as read; the version's refusal ([`CODE_INVALID_PACK`]) when
    /// they refuse a pack.
    ///
    /// # Errors
    /// [`CoreError::PackRefused`]; the content store's.
    pub async fn validate(
        &self,
        files: &BTreeMap<String, FileMeta>,
        reader: &dyn TreeRead,
    ) -> Result<Checked> {
        let paths: Vec<&String> = files.keys().filter(|p| read_by_check(p)).collect();
        let over: Vec<Refusal> = paths
            .iter()
            .filter_map(|path| {
                let max = file_limit(path, &self.settings)?;
                let size = usize::try_from(files[*path].size).unwrap_or(usize::MAX);
                (size > max).then(|| Refusal {
                    step: Step::B3,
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
        let mut read: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for path in paths {
            if let Some(bytes) = reader.read(path).await? {
                read.insert(path.clone(), bytes);
            }
        }
        let checked = self.report_of(read).await?;
        if !checked.0.ok() {
            return Err(refused(&checked.0));
        }
        Ok(checked)
    }

    /// `clax_pack::check` of `files`, on the runtime's blocking pool when
    /// called on a runtime's thread; with `files`.
    ///
    /// # Errors
    /// `TaskFailed` when the blocking pool lost the check.
    pub async fn report_of(&self, files: BTreeMap<String, Vec<u8>>) -> Result<Checked> {
        let (settings, reserved) = (self.settings.clone(), self.reserved.clone());
        let validate = move || {
            let report = clax_pack::check(&files, &settings, &reserved);
            (report, files)
        };
        if clax_rt::in_runtime() {
            clax_rt::spawn_blocking(validate)
                .await
                .map_err(|_| CoreError::TaskFailed)
        } else {
            Ok(validate())
        }
    }
}

/// The reader of a [`VersionTree`]'s files.
struct TreeFiles<'a, 'b>(&'a VersionTree<'b>);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for TreeFiles<'_, '_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.0.read(path).await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl VersionCheck for PackCheck {
    async fn check(&self, tree: &VersionTree<'_>) -> Result<()> {
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let key = files_key(tree.files, &paths);
        if key.as_deref().is_some_and(|k| self.was_passed(k)) {
            return Ok(());
        }
        self.validate(tree.files, &TreeFiles(tree)).await?;
        if let Some(key) = key {
            self.keep(key);
        }
        Ok(())
    }
}

/// Installs the packs' version check on `state`'s store
/// ([`PackCheck::for_daemon`]): on a native daemon, local or hosted, and
/// on the hosted Worker alike.
pub fn install(state: &clax_http::state::AppState) {
    state
        .store
        .set_version_check(Arc::new(PackCheck::for_daemon()));
}

/// Whether the check reads the file at `path`: `clax.json` and what is
/// under `packs/`.
#[must_use]
pub fn read_by_check(path: &str) -> bool {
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

/// A version's check: the check's report and the files it read.
pub type Checked = (Report, BTreeMap<String, Vec<u8>>);

/// [`Checked`]s by the [`files_key`] of the files they were made of.
type CheckCache = VecDeque<(String, Arc<Checked>)>;

/// The [`Checked`] of a set of pack files, by [`files_key`], newest last:
/// the same files check the same, whatever artifact or version holds them.
static CHECKED: std::sync::LazyLock<Mutex<CheckCache>> =
    std::sync::LazyLock::new(|| Mutex::new(VecDeque::new()));

/// The check's report over the `clax.json` and `packs/` files of version
/// `n` of `id`, and those files by path from the clax's root, refusals
/// and all. Made once for each set of files (by their SHA-256) among the
/// last [`cached`], the check run on the runtime's blocking pool.
///
/// # Errors
/// `NotFound` for a missing version; the content store's.
pub async fn check_version(st: &Store, id: &ArtifactId, n: u32) -> Result<Arc<Checked>> {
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
    let checked = Arc::new(PackCheck::for_daemon().report_of(files).await?);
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
/// API reference, section 7; `crate::routes::packs`): what its descriptor
/// says and its library's page module.
#[derive(Clone, Debug)]
pub struct PagePack {
    pub name: String,
    /// The Pack API version it is written against.
    pub clax_pack: String,
    /// Its hash (the Pack API reference, section 8).
    pub hash: String,
    /// `pack.json`'s `needs`: `{db: {read, write}, packs}`.
    pub needs: Value,
    /// Its surface in the canonical manifest notation, as JSON.
    pub surface: Value,
    /// Its operations, by name below the surface.
    pub library: Vec<String>,
    /// [`clax_pack::Library::page_module`] of its library; `None` without
    /// one.
    pub module: Option<clax_pack::PageModule>,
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

/// The pack `name` version `n` of `id` carries, as its page loads it;
/// `None` for a name that is no pack of that version: one its `clax.json`
/// does not list. A version's packs passed the check before it was
/// recorded, so each pack it lists is valid here (`None` otherwise). The
/// check's report is [`check_version`]'s, made once for each set of pack
/// files among the last [`cached`], so a page's loads read and check
/// nothing again.
///
/// # Errors
/// `NotFound` for a missing version; the content store's.
pub async fn page_pack(
    st: &Store,
    id: &ArtifactId,
    n: u32,
    name: &str,
) -> Result<Option<PagePack>> {
    let v = st.get_version(id, n)?.ok_or(CoreError::NotFound)?;
    let lists = match st.listed_packs(id, n, &v.files).await? {
        Some(packs) => packs.iter().any(|p| p == name),
        None => false,
    };
    if !lists {
        return Ok(None);
    }
    let checked = check_version(st, id, n).await?;
    Ok(checked
        .0
        .valid
        .iter()
        .find(|p| p.name == name)
        .map(PagePack::of))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
