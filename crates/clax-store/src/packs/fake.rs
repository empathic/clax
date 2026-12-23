//! A version check for the store's tests: it passes each version, or
//! refuses it, and keeps every tree it is given.

use crate::Store;
use clax_core::packs::{Described, PackRefused, VersionCheck, VersionTree};
use clax_core::{ArtifactId, Result};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A tree [`Check`] was given.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seen {
    pub artifact: ArtifactId,
    pub n: u32,
    pub packs: Vec<String>,
    /// Every path of the version.
    pub paths: Vec<String>,
    /// The bytes of `clax.json` and each file under `packs/`, as read.
    pub read: BTreeMap<String, Vec<u8>>,
}

#[derive(Default)]
pub(crate) struct Check {
    pub seen: Mutex<Vec<Seen>>,
    /// Refuse every version, `invalid_pack`, after reading it.
    pub refuse: AtomicBool,
}

impl Check {
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn refuse(&self, on: bool) {
        self.refuse.store(on, Ordering::Relaxed);
    }
}

#[async_trait::async_trait]
impl VersionCheck for Check {
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Option<Described>> {
        let mut read = BTreeMap::new();
        for path in tree.files.keys() {
            if (path == "clax.json" || path.starts_with("packs/"))
                && let Some(bytes) = tree.read(path).await?
            {
                read.insert(path.clone(), bytes);
            }
        }
        self.seen.lock().unwrap().push(Seen {
            artifact: tree.artifact.clone(),
            n: tree.n,
            packs: tree.packs.to_vec(),
            paths: tree.files.keys().cloned().collect(),
            read,
        });
        if self.refuse.load(Ordering::Relaxed) {
            let mut detail = serde_json::Map::new();
            detail.insert(
                "refusals".into(),
                serde_json::json!([{"file": "packs/board/pack.json", "place": "/needs/db/read/2",
                                    "code": "invalid_path", "message": "a bad path"}]),
            );
            return Err(PackRefused {
                code: clax_core::packs::CODE_INVALID_PACK,
                message: "a pack of this clax is refused".into(),
                detail,
            }
            .into());
        }
        Ok(None)
    }
}

/// Installs a fresh [`Check`] on `store`.
pub(crate) fn accept(store: &Store) -> Arc<Check> {
    let check = Arc::new(Check::default());
    store.set_version_check(check.clone());
    check
}
