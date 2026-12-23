//! The packs a version lists, and the check of them every version passes
//! before it is recorded (the Pack API reference,
//! `docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md`, sections 1.1
//! and 9).
//!
//! A version *lists packs* when its `clax.json` is a manifest
//! ([`crate::manifest::parse`]) whose `packs` names at least one pack
//! ([`listed`]). Only such a version is checked: one with no `clax.json`,
//! a `clax.json` without `packs`, or `packs` empty has no packs, and a
//! `packs/` directory of its own is ordinary files.
//!
//! The store calls the installed [`VersionCheck`] for every way a version
//! is made (`clax_store`'s `record_version_locked`, and a fork), under
//! the artifact's content lock, after the version's files are known and
//! before anything of it is written. The check passes the version or
//! refuses it ([`CODE_INVALID_PACK`], [`CoreError::PackRefused`]). A store
//! with no check installed refuses a version that lists packs
//! ([`CODE_PACKS_UNAVAILABLE`]) instead of recording packs nothing
//! checked. What a pack is, the version's files say. A check may hand the
//! store what it worked out of them ([`Described`]), which the store keeps
//! beside the artifact's assets ([`description_asset`]) so that serving a
//! pack reads it and checks nothing again.

use crate::model::FileMeta;
use crate::{ArtifactId, CoreError, Result};
use serde_json::Value;
use std::collections::BTreeMap;

/// The code of a version refused because a pack it lists breaks a rule of
/// the Pack API (reference section 9).
pub const CODE_INVALID_PACK: &str = "invalid_pack";

/// The code of a version that lists packs, refused by a store that cannot
/// check them (no [`VersionCheck`] installed).
pub const CODE_PACKS_UNAVAILABLE: &str = "packs_unavailable";

/// The directory a clax's packs are under, each in its own.
pub const PACKS_DIR: &str = "packs";

/// The refusal of a version that lists packs on a store with no check.
#[must_use]
pub fn packs_unavailable() -> CoreError {
    CoreError::invalid(
        CODE_PACKS_UNAVAILABLE,
        "this Clax's store checks no packs, so a version whose clax.json lists packs is not published here: remove \"packs\" from clax.json, or publish it to a Clax that checks them",
    )
}

/// The packs the `clax.json` whose bytes are `bytes` lists, in its order:
/// `None` when it is not a manifest, has no `packs`, or `packs` is empty.
#[must_use]
pub fn listed(bytes: &[u8]) -> Option<Vec<String>> {
    crate::manifest::parse(bytes)
        .ok()
        .and_then(|m| m.packs)
        .filter(|packs| !packs.is_empty())
}

/// Whether `path` is under `packs/`.
#[must_use]
pub fn is_pack_path(path: &str) -> bool {
    path.strip_prefix(PACKS_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Reads a file of the version a [`VersionTree`] describes.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait TreeRead: Send + Sync {
    /// The bytes of `path` in the version; `None` when it has no such file.
    ///
    /// # Errors
    /// The content store's.
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>>;
}

/// The version about to be recorded, as a [`VersionCheck`] is given it.
pub struct VersionTree<'a> {
    /// The artifact.
    pub artifact: &'a ArtifactId,
    /// The version's number.
    pub n: u32,
    /// The packs its `clax.json` lists ([`listed`]): never empty.
    pub packs: &'a [String],
    /// Every file of the version, by path from its root, carried and sent
    /// alike. `sha256` is the file's when the store knows it without
    /// reading the file (every file written since file hashes were kept),
    /// so a check may key what it learnt of a set of files by their hashes
    /// and read nothing.
    pub files: &'a BTreeMap<String, FileMeta>,
    reader: &'a dyn TreeRead,
}

impl<'a> VersionTree<'a> {
    /// The tree of version `n` of `artifact`, listing `packs`, whose files
    /// are `files`, read through `reader`.
    #[must_use]
    pub fn new(
        artifact: &'a ArtifactId,
        n: u32,
        packs: &'a [String],
        files: &'a BTreeMap<String, FileMeta>,
        reader: &'a dyn TreeRead,
    ) -> VersionTree<'a> {
        VersionTree {
            artifact,
            n,
            packs,
            files,
            reader,
        }
    }

    /// The bytes of the version's file `path`; `None` when [`Self::files`]
    /// has no such path.
    ///
    /// # Errors
    /// The content store's.
    pub async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        if !self.files.contains_key(path) {
            return Ok(None);
        }
        self.reader.read(path).await
    }
}

/// The check a store asks of every version that lists packs, before the
/// version is written (see the [module docs](self)).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait VersionCheck: Send + Sync {
    /// Passes `tree`, or refuses it. A pass may carry what the check
    /// worked out of the version's packs, for the store to keep.
    ///
    /// # Errors
    /// [`CoreError::PackRefused`] naming what refuses the version; the
    /// content store's, for a file that could not be read.
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Option<Described>>;
}

/// What a [`VersionCheck`] worked out of the packs of a version it passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Described {
    /// Names the files it was made of: lowercase hexadecimal, the same for
    /// the same files whatever version or artifact holds them.
    pub key: String,
    /// The description, in the check's own format.
    pub bytes: Vec<u8>,
}

/// The asset of `artifact` that holds the [`Described`] whose key is
/// `key`: `packs-<key>.json`. No asset row names it, so no asset route
/// serves it, and it goes when the artifact's assets do.
#[must_use]
pub fn description_asset(artifact: &ArtifactId, key: &str) -> crate::content::AssetKey {
    crate::content::AssetKey {
        artifact: artifact.clone(),
        id: format!("packs-{key}"),
        ext: "json".into(),
    }
}

/// Why a version that lists packs is refused: a code a client acts on
/// ([`CODE_INVALID_PACK`]), a sentence, and the members the error object
/// carries beside them, such as `refusals`.
#[derive(Clone, Debug, PartialEq)]
pub struct PackRefused {
    pub code: &'static str,
    pub message: String,
    /// The members an error object adds beside `code` and `message`.
    pub detail: serde_json::Map<String, Value>,
}

impl From<PackRefused> for CoreError {
    fn from(r: PackRefused) -> CoreError {
        CoreError::PackRefused(Box::new(r))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_lists_packs_only_with_a_name_in_packs() {
        assert_eq!(
            listed(br#"{"packs": ["board", "notes"]}"#),
            Some(vec!["board".to_string(), "notes".to_string()])
        );
        for none in [
            &br#"{"capabilities": {}}"#[..],
            br#"{"capabilities": {}, "packs": []}"#,
            br#"{"theme": "dark"}"#,
            b"not json",
        ] {
            assert_eq!(listed(none), None, "{}", String::from_utf8_lossy(none));
        }
    }

    #[test]
    fn a_pack_path_is_under_the_packs_directory() {
        assert!(is_pack_path("packs/board/pack.json"));
        assert!(!is_pack_path("packs"));
        assert!(!is_pack_path("packsx/a"));
        assert!(!is_pack_path("index.html"));
    }
}
