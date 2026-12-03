//! The check every version passes before it is recorded, for the packs its
//! `clax.json` lists (the packs design, section 5, "What is checked when a
//! pack is written"; the Pack API reference, sections 1.1 and 11).
//!
//! A version *lists packs* when its `clax.json` is a manifest
//! ([`crate::manifest::read`]) whose `bot.packs` names at least one pack.
//! Only such a version is checked: one with no `clax.json`, a `clax.json`
//! without `bot`, or `bot.packs` empty has no packs, and a `packs/`
//! directory of its own is ordinary files.
//!
//! The store calls one [`VersionCheck`] for every way a version is made
//! (`clax_store`'s `record_version_locked`, and a fork), under the
//! artifact's content lock, after the version's files are known and before
//! anything of it is written. The check is given the whole version
//! ([`VersionTree`]: its files carried from the version below as well as
//! those sent) and answers the packs the version carries
//! ([`VersionPack`]), which the store records with the version, or refuses
//! the version ([`CoreError::PackRefused`]). It may be slow and fallible: it
//! holds a store worker and the artifact's content lock, never a
//! transaction.
//!
//! A store with no check installed refuses a version that lists packs
//! ([`CODE_PACKS_UNAVAILABLE`]) instead of recording packs nothing checked.

use crate::model::FileMeta;
use crate::{ArtifactId, CoreError, Result};
use serde_json::Value;
use std::collections::BTreeMap;

/// The code of a version refused because a pack it lists breaks a rule of
/// the Pack API (reference section 11).
pub const CODE_INVALID_PACK: &str = "invalid_pack";

/// The code of a version that lists packs, refused by a Clax that cannot
/// check them (no [`VersionCheck`] installed: the hosted Worker today).
pub const CODE_PACKS_UNAVAILABLE: &str = "packs_unavailable";

/// The refusal of a version that lists packs on a store with no check.
#[must_use]
pub fn packs_unavailable() -> CoreError {
    CoreError::invalid(
        CODE_PACKS_UNAVAILABLE,
        "this Clax cannot check packs, so a version whose clax.json lists packs (bot.packs) is not published here: remove bot.packs, or publish to a Clax that runs packs",
    )
}

/// The packs the `clax.json` whose bytes are `bytes` lists, in its order:
/// `None` when it is not a manifest, has no `bot`, or `bot.packs` is empty.
#[must_use]
pub fn listed(bytes: &[u8]) -> Option<Vec<String>> {
    crate::manifest::read(bytes)
        .ok()
        .and_then(|m| m.bot)
        .map(|b| b.packs)
        .filter(|packs| !packs.is_empty())
}

/// Reads a file of the version a [`VersionTree`] describes.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait TreeRead: Send + Sync {
    /// The bytes of `path` in the version; `None` when it has no such file.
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

/// A pack a version carries, as the check answered it and the store records
/// it (`pack_versions`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionPack {
    /// Its name, its directory's under `packs/`.
    pub name: String,
    /// Its hash (Pack API reference, section 10): `sha256:` and 64
    /// lowercase hex digits.
    pub hash: String,
    /// The Pack API version its `pack.json` names, `major.minor`.
    pub clax_pack: String,
    /// Its manifest's `data` (reference 9.4).
    pub data: u32,
}

impl VersionPack {
    /// Whether `hash` is a pack hash as the store keeps one.
    #[must_use]
    pub fn hash_ok(hash: &str) -> bool {
        hash.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    }
}

/// The check a store asks of every version that lists packs, before the
/// version is written.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait VersionCheck: Send + Sync {
    /// The packs `tree` carries, one for each pack its `clax.json` lists, in
    /// that order; or the version's refusal.
    ///
    /// # Errors
    /// [`CoreError::PackRefused`] naming what refuses the version; the
    /// content store's, for a file that could not be read.
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Vec<VersionPack>>;
}

/// Why a version that lists packs is refused: a code a client acts on
/// ([`CODE_INVALID_PACK`], and the tests' codes of a later step), a
/// sentence, and the members the error object carries beside them, such as
/// `refusals`.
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
    fn a_manifest_lists_packs_only_with_a_name_in_bot_packs() {
        assert_eq!(
            listed(br#"{"bot": {"packs": ["board", "notes"]}}"#),
            Some(vec!["board".to_string(), "notes".to_string()])
        );
        for none in [
            &br#"{"capabilities": {}}"#[..],
            br#"{"capabilities": {}, "bot": {"packs": []}}"#,
            br#"{"theme": "dark"}"#,
            b"not json",
        ] {
            assert_eq!(listed(none), None, "{}", String::from_utf8_lossy(none));
        }
    }

    #[test]
    fn a_pack_hash_is_sha256_and_64_lowercase_hex_digits() {
        let hex = "0123456789abcdef".repeat(4);
        assert!(VersionPack::hash_ok(&format!("sha256:{hex}")));
        assert!(!VersionPack::hash_ok(&hex));
        assert!(!VersionPack::hash_ok(&format!(
            "sha256:{}",
            hex.to_uppercase()
        )));
        assert!(!VersionPack::hash_ok(&format!("sha256:{hex}0")));
    }
}
