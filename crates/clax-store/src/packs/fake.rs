//! A version check for the store's tests: it answers each pack a version
//! lists, or refuses the version, and keeps every tree it is given.

use crate::Store;
use clax_core::packs::{PackForRuns, PackRefused, VersionCheck, VersionPack, VersionTree};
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
    /// Who pays for its cases.
    pub payer: Option<clax_core::packs::Payer>,
}

#[derive(Default)]
pub(crate) struct Check {
    pub seen: Mutex<Vec<Seen>>,
    /// Refuse every version, `invalid_pack`, after reading it.
    pub refuse: AtomicBool,
    /// Answer this, whatever the version lists.
    pub answer: Mutex<Option<Vec<VersionPack>>>,
}

impl Check {
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn refuse(&self, on: bool) {
        self.refuse.store(on, Ordering::Relaxed);
    }
}

/// The hash the fake answers for the pack `name` whose `pack.json` is
/// `manifest` (empty when it has none).
pub(crate) fn hash_of(name: &str, manifest: &[u8]) -> String {
    let mut bytes = name.as_bytes().to_vec();
    bytes.extend_from_slice(manifest);
    format!("sha256:{}", clax_core::audit::sha256_hex(&bytes))
}

#[async_trait::async_trait]
impl VersionCheck for Check {
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Vec<VersionPack>> {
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
            read: read.clone(),
            payer: tree.payer.clone(),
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
        if let Some(answer) = self.answer.lock().unwrap().clone() {
            return Ok(answer);
        }
        Ok(tree
            .packs
            .iter()
            .map(|name| {
                let manifest = read
                    .get(&format!("packs/{name}/pack.json"))
                    .cloned()
                    .unwrap_or_default();
                VersionPack {
                    name: name.clone(),
                    hash: hash_of(name, &manifest),
                    clax_pack: "1.0".into(),
                    data: 1,
                }
            })
            .collect())
    }

    /// Each pack has no dependency, the one operation `<name>.cards`, and
    /// its files but `cases/`.
    async fn for_runs(
        &self,
        tree: &VersionTree<'_>,
        packs: &[VersionPack],
    ) -> Result<Vec<PackForRuns>> {
        let mut out = Vec::new();
        for p in packs {
            let dir = format!("packs/{}/", p.name);
            let mut texts = BTreeMap::new();
            for path in tree.files.keys() {
                let Some(rel) = path.strip_prefix(&dir) else {
                    continue;
                };
                if rel.starts_with("cases/") {
                    continue;
                }
                if let Some(bytes) = tree.read(path).await? {
                    texts.insert(
                        rel.to_string(),
                        String::from_utf8_lossy(&bytes).into_owned(),
                    );
                }
            }
            out.push(PackForRuns {
                name: p.name.clone(),
                deps: BTreeMap::new(),
                operations: vec![format!("{}.cards", p.name)],
                texts,
            });
        }
        Ok(out)
    }
}

/// Installs a fresh [`Check`] on `store`.
pub(crate) fn accept(store: &Store) -> Arc<Check> {
    let check = Arc::new(Check::default());
    store.set_version_check(check.clone());
    check
}
