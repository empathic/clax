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

/// Who pays for the test cases a version check runs (the Pack API
/// reference, 9.2, "Who pays"): the person a publish acts for, or the
/// ClaxBot run whose `draft.publish` made the version.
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
    /// The artifact the version is copied from, for a fork: what was
    /// decided of its packs there may be carried ([`VersionTree::with_source`]).
    pub source: Option<&'a ArtifactId>,
    /// Whether this is a pushed commit checked again, one an earlier check
    /// refused for its packs' tests: what was kept of them answers, and
    /// nothing runs again ([`VersionTree::kept_only`]).
    pub kept_only: bool,
    /// For a candidate's acceptance, what its own checks decided on this
    /// build, by pack hash ([`VersionTree::checked_by`]): the packs it
    /// brings are answered from these (else from a decided result kept on
    /// this build) and no case runs, whatever is kept.
    pub checked: Option<&'a BTreeMap<String, CasesRun>>,
    /// Who pays for the cases its check runs ([`VersionTree::paid_by`]);
    /// `None` for a version no person or run made (Clax's own), whose
    /// cases whoever answers for the clax pays for.
    pub payer: Option<Payer>,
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
            checked: None,
            payer: None,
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

    /// This tree, a candidate's accepted on what its checks decided on
    /// this build, by pack hash (see [`VersionTree::checked`](Self::checked)).
    #[must_use]
    pub fn checked_by(mut self, checked: &'a BTreeMap<String, CasesRun>) -> VersionTree<'a> {
        self.checked = Some(checked);
        self
    }

    /// This tree, its cases paid for by `payer` (see [`Self::payer`]).
    #[must_use]
    pub fn paid_by(mut self, payer: Option<Payer>) -> VersionTree<'a> {
        self.payer = payer;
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

    /// What a run needs of each of `packs`, this check's answer for
    /// `tree` ([`PackForRuns`]), asked after [`check`](Self::check) passed
    /// and before anything of the version is written. By default nothing:
    /// the store then records nothing of the packs but what
    /// [`VersionPack`] says.
    ///
    /// # Errors
    /// The content store's, for a file that could not be read.
    async fn for_runs(
        &self,
        tree: &VersionTree<'_>,
        packs: &[VersionPack],
    ) -> Result<Vec<PackForRuns>> {
        let _ = (tree, packs);
        Ok(Vec::new())
    }

    /// Whether `pack`, at version `n` of `artifact`, may bind into a new
    /// run or a page's registration on this build: only when its tests
    /// passed here ([`Bindable`]). A check that keeps no result for the
    /// hash on this build starts deciding it in the background, once, and
    /// answers [`Bindable::Undecided`] meanwhile; one whose kept result is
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

    /// The packs of `tree` whose cases must run before it is accepted,
    /// running none: a pack it brings in or changes with no decided
    /// result on this build ([`Due`]). A version with none due is checked
    /// in one step ([`check`](Self::check)); one with some is proposed as
    /// a candidate whose checks run them (`clax_store`'s `candidates`).
    /// By default none is.
    ///
    /// # Errors
    /// The version's refusal, as [`check`](Self::check) gives it, when its
    /// static checks refuse it or a pack's kept result is failed; who
    /// pays's refusal (`credits_exhausted`) when some are due and they
    /// cannot pay; the content store's.
    async fn due(&self, tree: &VersionTree<'_>) -> Result<Due> {
        let _ = tree;
        Ok(Due::default())
    }

    /// Runs the cases of `pack`, one of `tree`'s [`Due`] packs, within the
    /// suite's budget measured from `started`, charges who pays for them,
    /// and keeps the result as [`check`](Self::check) keeps one.
    ///
    /// # Errors
    /// `credits_exhausted` when who pays cannot; the content store's and
    /// the store's. By default `packs_unavailable`.
    async fn run_cases(
        &self,
        tree: &VersionTree<'_>,
        pack: &str,
        started: chrono::DateTime<chrono::Utc>,
    ) -> Result<CasesRun> {
        let _ = (tree, pack, started);
        Err(packs_unavailable())
    }
}

/// The packs of a version whose cases must run before it is accepted
/// ([`VersionCheck::due`]), and the build their results are kept under.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub packs: Vec<VersionPack>,
    pub build: String,
}

/// What one pack's cases came to ([`VersionCheck::run_cases`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CasesOutcome {
    Passed,
    Failed,
    Inconclusive,
}

/// One pack's cases, run ([`VersionCheck::run_cases`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CasesRun {
    pub outcome: CasesOutcome,
    pub passed: u32,
    pub total: u32,
    /// Each case that did not pass, by name, and its status (`failed`,
    /// `inconclusive`).
    pub failing: Vec<(String, String)>,
    /// The compute they used (MiB·ms), charged to who pays.
    pub compute: i64,
    /// The credits that charge came to (thousandths).
    pub credits_milli: i64,
}

/// What a pack hash's tests on this build allow ([`VersionCheck::bindable`]):
/// only a hash whose tests passed here binds into a new run or a page's
/// registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bindable {
    /// Its tests passed on this build (or the check runs none).
    Binds,
    /// Its tests are decided failed on this build (or this build's static
    /// checks no longer let it in): refused [`CODE_TESTS_FAILED`] until a
    /// version whose pack passes them is published.
    Failed,
    /// No result of its tests is kept on this build yet (a new build, or
    /// one pruned): they are being run in the background. Refused
    /// [`CODE_TESTS_INCONCLUSIVE`]; the same request may pass once they
    /// pass.
    Undecided,
    /// Its tests are kept inconclusive on this build: a
    /// case ran out of CPU or memory, or was not reached within the
    /// suite's time. Refused [`CODE_TESTS_INCONCLUSIVE`]; no request runs
    /// them again, only the clax's next publish (a republish of the same
    /// files included), so the pack's cases must be fixed and the pack
    /// published again.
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
