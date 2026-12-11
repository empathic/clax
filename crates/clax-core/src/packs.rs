//! The packs a version carries, and the check of them every version
//! passes before it is recorded (the Pack API reference, sections 1.1, 9
//! and 11).
//!
//! A version *lists packs* when its `clax.json` is a manifest
//! ([`crate::manifest::parse`]) whose `packs` names at least one pack
//! ([`listed`]). Only such a version is checked: one with no `clax.json`,
//! a `clax.json` without `packs`, or `packs` empty has no packs, and a
//! `packs/` directory of its own is ordinary files.
//!
//! Two things look at a version's packs, each through its own seam:
//!
//! - **The version check** ([`VersionCheck`]), the static one: the store
//!   calls it for every way a version is made (`clax_store`'s
//!   `record_version_locked`, and a fork), under the artifact's content
//!   lock, after the version's files are known and before anything of it
//!   is written. It answers the packs the version carries
//!   ([`VersionPack`]) and what a run needs of each ([`PackForRuns`]),
//!   which the store records with the version, or refuses the version
//!   ([`CODE_INVALID_PACK`], [`CoreError::PackRefused`]). A store with no
//!   check installed refuses a version that lists packs
//!   ([`CODE_PACKS_UNAVAILABLE`]) instead of recording packs nothing
//!   checked.
//! - **The packs' tests**, a check of proposed versions
//!   ([`crate::checks::Check`], registered as `packs`): a proposal that
//!   brings a pack whose tests have not passed on this build is kept as a
//!   candidate until they are decided, and published only when they pass.
//!   A creation, a fork and the other ways a version is made that are not
//!   proposals run no test: such a pack is undecided until its suite is
//!   decided in the background ([`Bindable::Undecided`]).

use crate::model::FileMeta;
use crate::{ArtifactId, CoreError, Result};
use serde_json::Value;
use std::collections::BTreeMap;

/// The code of a version refused because a pack it lists breaks a rule of
/// the Pack API (reference section 11).
pub const CODE_INVALID_PACK: &str = "invalid_pack";

/// The code of a refusal of a pack whose tests failed on this build: a
/// new run that would bind it ([`Bindable::Failed`]). A proposal whose
/// pack fails its tests is refused as any failed check is
/// (`check_failed`, naming `packs:<pack>`).
pub const CODE_TESTS_FAILED: &str = "tests_failed";

/// The code of a refusal of a pack whose tests are not decided passed on
/// this build: not yet run, or inconclusive ([`Bindable::Undecided`],
/// [`Bindable::Inconclusive`]). A proposal whose pack's tests are
/// inconclusive is refused as any inconclusive check is
/// (`check_inconclusive`, naming `packs:<pack>`).
pub const CODE_TESTS_INCONCLUSIVE: &str = "tests_inconclusive";

/// The code of a version that lists packs, refused by a Clax that cannot
/// check them (no [`VersionCheck`] installed: the hosted Worker until it
/// installs one).
pub const CODE_PACKS_UNAVAILABLE: &str = "packs_unavailable";

/// The registrant of the packs' tests among the checks of proposed
/// versions (`crate::checks`): each check it runs is named
/// `packs:<pack>`.
pub const CHECK_REGISTRANT: &str = "packs";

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

/// Who pays for a pack's test cases run outside a proposal (the Pack API
/// reference, 9.2, "Who pays"): a suite decided in the background is the
/// clax's own, paid by whoever answers for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payer {
    /// A person, by person key (`*owner`, or a person's public ID).
    Person(String),
    /// A ClaxBot run: its person (`person`), charged on run `run`'s step
    /// `step`, as the run's own usage is.
    Run {
        person: String,
        run: String,
        step: i64,
    },
}

impl Payer {
    /// The person who pays.
    #[must_use]
    pub fn person(&self) -> &str {
        match self {
            Payer::Person(p) | Payer::Run { person: p, .. } => p,
        }
    }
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

/// What a run needs of a pack a version carries, read from the
/// version's files by the check: the store records it with the version,
/// in the version's own transaction (`clax_store`'s `pack_runs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackForRuns {
    /// The pack's name.
    pub name: String,
    /// The packs its library calls (reference 8.10), by name, at the hash
    /// the version carries of each.
    pub deps: BTreeMap<String, String>,
    /// Every operation its library defines (`<pack>.<op>`): what a thread
    /// run that binds the pack is given.
    pub operations: Vec<String>,
    /// The text of each of its files but its `cases/`, by path from the
    /// pack's directory.
    pub texts: BTreeMap<String, String>,
}

/// The check a store asks of every version that lists packs, before the
/// version is written (see the [module docs](self)).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait VersionCheck: Send + Sync {
    /// The packs `tree` carries, one for each pack its `clax.json` lists,
    /// with what a run needs of each; or the version's refusal.
    ///
    /// # Errors
    /// [`CoreError::PackRefused`] naming what refuses the version; the
    /// content store's, for a file that could not be read.
    async fn check(&self, tree: &VersionTree<'_>) -> Result<(Vec<VersionPack>, Vec<PackForRuns>)>;

    /// Whether `pack`, at version `n` of `artifact`, may bind into a new
    /// run on this build: only when its tests passed here ([`Bindable`]).
    /// A check that keeps no result for the hash on this build starts
    /// deciding it in the background, once, and answers
    /// [`Bindable::Undecided`] meanwhile; one whose kept result is
    /// inconclusive answers [`Bindable::Inconclusive`] and starts nothing.
    /// A run already bound keeps its pack whatever this answers. By
    /// default every pack binds.
    ///
    /// # Errors
    /// The store's.
    fn bindable(&self, artifact: &ArtifactId, n: u32, pack: &VersionPack) -> Result<Bindable> {
        let _ = (artifact, n, pack);
        Ok(Bindable::Binds)
    }

    /// The build of Clax this check keeps its packs' test results under,
    /// the one [`bindable`](Self::bindable) reads; `None` for a check that
    /// runs no tests.
    fn tests_build(&self) -> Option<String> {
        None
    }
}

/// What a pack hash's tests on this build allow ([`VersionCheck::bindable`]):
/// only a hash whose tests passed here binds into a new run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bindable {
    /// Its tests passed on this build (or the check runs none).
    Binds,
    /// Its tests are decided failed on this build (or this build's static
    /// checks no longer let it in): refused [`CODE_TESTS_FAILED`] until a
    /// version whose pack passes them is published.
    Failed,
    /// No result of its tests is kept on this build yet (a new build, one
    /// pruned, or a version that was not a proposal: a creation, a fork):
    /// they are being run in the background. Refused
    /// [`CODE_TESTS_INCONCLUSIVE`]; the same request may pass once they
    /// pass.
    Undecided,
    /// Its tests are kept inconclusive on this build: a case ran out of
    /// CPU or memory, or was not reached within the suite's time. Refused
    /// [`CODE_TESTS_INCONCLUSIVE`]; no request runs them again, only a
    /// proposal that carries the pack, so the pack's cases must be fixed
    /// and the pack published again.
    Inconclusive,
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
            Bindable::Undecided | Bindable::Inconclusive => Some(CODE_TESTS_INCONCLUSIVE),
        }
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
