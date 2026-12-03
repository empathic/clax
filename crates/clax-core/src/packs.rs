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

/// The code of a version refused because a case of a pack it carries
/// failed (the Pack API reference, 9.2). Its error object lists each pack
/// with a case that did not pass, under `packs`.
pub const CODE_TESTS_FAILED: &str = "tests_failed";

/// The code of a version refused because no case of its packs failed and
/// at least one could not be decided, twice (reference 9.2). A conflict:
/// the publish may pass once the person who answers for the clax accepts
/// the undecided result, or once the tests are decided on a later try.
pub const CODE_TESTS_INCONCLUSIVE: &str = "tests_inconclusive";

/// The code of a version that lists packs, refused by a Clax that cannot
/// check them (no [`VersionCheck`] installed; every Clax installs one
/// today: a local or hosted native daemon, and the hosted Worker).
pub const CODE_PACKS_UNAVAILABLE: &str = "packs_unavailable";

/// The refusal of a version that lists packs on a store with no check.
/// Every native daemon, local or hosted, and the hosted Worker install a
/// check, with a sandbox or without one (its tests are then undecided,
/// `tests_inconclusive`).
#[must_use]
pub fn packs_unavailable() -> CoreError {
    CoreError::invalid(
        CODE_PACKS_UNAVAILABLE,
        "this Clax's store checks no packs, so a version whose clax.json lists packs (bot.packs) is not published here: remove bot.packs, or publish it to a Clax that checks them",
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
    /// The artifact the version is copied from, for a fork: what was
    /// decided of its packs there may be carried ([`VersionTree::with_source`]).
    pub source: Option<&'a ArtifactId>,
    /// Whether this is a pushed commit checked again, one an earlier check
    /// refused for its packs' tests: what was kept of them answers, and
    /// nothing runs again ([`VersionTree::kept_only`]).
    pub kept_only: bool,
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
            source: None,
            kept_only: false,
            reader,
        }
    }

    /// This tree, copied from `source` (a fork).
    #[must_use]
    pub fn with_source(mut self, source: &'a ArtifactId) -> VersionTree<'a> {
        self.source = Some(source);
        self
    }

    /// This tree, answered from what was kept of its packs' tests when
    /// `kept` (see [`VersionTree::kept_only`](Self::kept_only)).
    #[must_use]
    pub fn kept_only(mut self, kept: bool) -> VersionTree<'a> {
        self.kept_only = kept;
        self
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

/// What a pack a version carries brings into force with it, as the check
/// read its files: the store keeps it in the version's own transaction, so
/// the pack is in force once the version is current, with no person's
/// action (`clax_store`'s `pack_approvals`).
#[derive(Clone, Debug, PartialEq)]
pub struct PackBrought {
    /// The pack's name.
    pub name: String,
    /// `pack.json`'s `needs`, `{}` when it has none.
    pub needs: Value,
    /// The packs its library calls (reference 8.10), by name, at the hash
    /// the version carries of each.
    pub deps: BTreeMap<String, String>,
    /// The operations (`<pack>.<op>`) it brings to ClaxBot's thread runs.
    pub thread_ops: Vec<String>,
    /// The text of each of its files but its `cases/`, by path from the
    /// pack's directory.
    pub texts: BTreeMap<String, String>,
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

    /// What each of `packs`, this check's answer for `tree`, brings into
    /// force with the version ([`PackBrought`]), asked after
    /// [`check`](Self::check) passed and before anything of the version is
    /// written. By default nothing: the store then keeps nothing of the
    /// packs but what [`VersionPack`] says.
    ///
    /// # Errors
    /// The content store's, for a file that could not be read.
    async fn brought(
        &self,
        tree: &VersionTree<'_>,
        packs: &[VersionPack],
    ) -> Result<Vec<PackBrought>> {
        let _ = (tree, packs);
        Ok(Vec::new())
    }

    /// Whether `pack`, at version `n` of `artifact`, may be approved, come
    /// into force or bind into a new run on this build: only when its tests
    /// passed here ([`Bindable`]). A check that has not decided them passed
    /// starts deciding them in the background and answers
    /// [`Bindable::Undecided`] meanwhile; a run already bound keeps its pack
    /// whatever this answers. By default every pack binds.
    ///
    /// # Errors
    /// The store's.
    fn bindable(&self, artifact: &ArtifactId, n: u32, pack: &VersionPack) -> Result<Bindable> {
        let _ = (artifact, n, pack);
        Ok(Bindable::Binds)
    }
}

/// What a pack hash's tests on this build allow ([`VersionCheck::bindable`]):
/// only a hash whose tests passed here may be approved, come into force,
/// or bind into a new run or a page's registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bindable {
    /// Its tests passed on this build (or the check runs none).
    Binds,
    /// Its tests are decided failed on this build: refused
    /// [`CODE_TESTS_FAILED`] until a version whose tests pass is published.
    Failed,
    /// Its tests have not passed on this build: not run here yet (a new
    /// build), being run, or undecided (accepted or not). They are being
    /// decided in the background: refused [`CODE_TESTS_INCONCLUSIVE`], and
    /// the same request may pass once they pass.
    Undecided,
}

impl Bindable {
    /// Whether the pack binds.
    #[must_use]
    pub fn binds(self) -> bool {
        self == Bindable::Binds
    }

    /// The code a refusal of a pack that does not bind gives; `None` for
    /// one that binds.
    #[must_use]
    pub fn code(self) -> Option<&'static str> {
        match self {
            Bindable::Binds => None,
            Bindable::Failed => Some(CODE_TESTS_FAILED),
            Bindable::Undecided => Some(CODE_TESTS_INCONCLUSIVE),
        }
    }
}

/// Why a version that lists packs is refused: a code a client acts on
/// ([`CODE_INVALID_PACK`], [`CODE_TESTS_FAILED`],
/// [`CODE_TESTS_INCONCLUSIVE`]), a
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
