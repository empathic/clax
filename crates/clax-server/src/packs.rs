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
//! - The validation runs on tokio's blocking pool when it is called on a
//!   runtime's thread, so it never holds an async worker; on a store
//!   worker's thread, already one that may block, it runs in place.
//! - The limits are `clax_pack::Settings::default()`; a pack's surface may
//!   take no name of Clax's own (`Reserved::of` ClaxBot's surface).
//!
//! A hosted Worker installs no check, so its store refuses a version that
//! lists packs (`packs_unavailable`).

use clax_core::model::FileMeta;
use clax_core::packs::{CODE_INVALID_PACK, PackRefused, VersionCheck, VersionPack, VersionTree};
use clax_core::{CoreError, Result};
use clax_pack::{
    CLAX_JSON, Code, PACKS_DIR, Place, Refusal, Report, Settings, Step, file_limit, too_large,
};
use clax_store::Store;
use clax_surface::Reserved;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

/// How many checked sets of pack files [`PackCheck`] keeps the answer of.
pub const CACHED: usize = 32;

/// The check of a version's packs against the Pack API (see the [module
/// docs](self)).
pub struct PackCheck {
    settings: Settings,
    reserved: Reserved,
    /// The packs answered for a set of files, by [`files_key`], newest
    /// last.
    passed: Mutex<VecDeque<(String, Vec<VersionPack>)>>,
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

    /// The check a daemon installs: the reference's default limits, and
    /// the names Clax's own surface takes.
    #[must_use]
    pub fn for_daemon() -> PackCheck {
        PackCheck::new(
            Settings::default(),
            Reserved::of(&[clax_bot::api::definition()]),
        )
    }

    fn cached(&self, key: &str) -> Option<Vec<VersionPack>> {
        let passed = self.passed.lock().unwrap();
        passed
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, packs)| packs.clone())
    }

    fn keep(&self, key: String, packs: &[VersionPack]) {
        let mut passed = self.passed.lock().unwrap();
        passed.retain(|(k, _)| *k != key);
        if passed.len() == CACHED {
            passed.pop_front();
        }
        passed.push_back((key, packs.to_vec()));
    }
}

/// Installs a daemon's check ([`PackCheck::for_daemon`]) on `store`.
pub fn install(store: &Store) {
    store.set_version_check(Arc::new(PackCheck::for_daemon()));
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

#[async_trait::async_trait]
impl VersionCheck for PackCheck {
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Vec<VersionPack>> {
        let paths: Vec<&String> = tree.files.keys().filter(|p| read_by_check(p)).collect();
        let key = files_key(tree.files, &paths);
        if let Some(packs) = key.as_deref().and_then(|k| self.cached(k)) {
            return Ok(packs);
        }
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
                files.insert(path.clone(), bytes);
            }
        }
        let (settings, reserved) = (self.settings.clone(), self.reserved.clone());
        let validate = move || clax_pack::check(&files, &settings, &reserved);
        let report = if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::spawn_blocking(validate)
                .await
                .map_err(|_| CoreError::TaskFailed)?
        } else {
            validate()
        };
        if !report.ok() {
            return Err(refused(&report));
        }
        let packs: Vec<VersionPack> = report
            .valid
            .iter()
            .map(|p| VersionPack {
                name: p.name.clone(),
                hash: p.hash.to_string(),
                clax_pack: p.manifest.version.to_string(),
                data: p.manifest.data,
            })
            .collect();
        if let Some(key) = key {
            self.keep(key, &packs);
        }
        Ok(packs)
    }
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

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
