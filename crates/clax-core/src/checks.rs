//! Checks of proposed versions (docs/superpowers/specs/2026-12-03-proposed-versions-design.md).
//!
//! Every update of an artifact is proposed, off the version it is based
//! on, before it becomes the next version (`clax_store`'s `candidates`).
//! A **check** is what may decide a proposal: something registered with
//! the store ([`Check`], `Store::register_check`) that says, for each
//! proposal, which of its checks are due ([`Check::due`]) and then runs
//! each one ([`Check::run`]), outside the artifact's content lock.
//!
//! - **Nothing due**, the proposal is accepted at once: the version is made
//!   as the publish asked, in the same request, with nothing recorded of a
//!   proposal. With no check registered nothing is ever due.
//! - **Something due**, the proposal is kept (a candidate) with one check
//!   row per due check, each run once and decided `passed`, `failed` or
//!   `inconclusive` ([`Outcome`]). The candidate is published when every
//!   one passed and refused (`check_failed`, `check_inconclusive`) when one
//!   did not.
//!
//! A check is named `<registrant>:<what>` ([`name`]): who registered it
//! and what it checks. Its `detail` is the implementer's own JSON, kept on
//! its row and recorded with its decision (`check.result`): an implementer
//! puts there no file contents and no document values (the journal's rule;
//! Toolpath exports hash it under `no-text`). Its cost is the metered lines
//! it reports ([`Cost`]), charged to the person the proposal is for.

use crate::model::FileMeta;
use crate::{ArtifactId, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// When a proposal was made, on the store's clock ([`Check::run`]).
pub type Started = chrono::DateTime<chrono::Utc>;

/// The longest a check's name may be, in bytes.
pub const MAX_NAME: usize = 128;

/// A check's name: who registered it and what it checks.
#[must_use]
pub fn name(registrant: &str, what: &str) -> String {
    format!("{registrant}:{what}")
}

/// Reads a proposed version's files ([`Proposal::reader`]).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait ProposalRead: Send + Sync {
    /// The bytes of `path` in the proposed version; `None` when it has no
    /// such file.
    ///
    /// # Errors
    /// The content store's.
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>>;
}

/// A proposed version, as a check sees it.
pub struct Proposal<'a> {
    pub artifact: &'a ArtifactId,
    /// The version it is based on.
    pub base: u32,
    /// Every file of the proposed version, as a version lists them.
    pub files: &'a BTreeMap<String, FileMeta>,
    /// The paths it carries unchanged from `base`.
    pub carried: &'a [String],
    /// The person it is for (a person key), who pays for its checks; `None`
    /// for a proposal no person made.
    pub person: Option<&'a str>,
    pub reader: &'a dyn ProposalRead,
}

/// One check a registered [`Check`] says is due on a proposal.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    /// What it checks: the part of its name after the registrant.
    pub what: String,
    /// Its implementer's detail at the start, handed back to
    /// [`Check::run`].
    pub detail: Value,
}

/// What a check decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
    /// It could not decide: the proposal is refused, as for a failure.
    Inconclusive,
}

/// One metered line a check's run used: a cost line of the instance's
/// prices and its quantity in the line's base unit (MiB·ms, tokens, …).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    pub line: String,
    pub qty: i64,
}

/// A check's decision ([`Check::run`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Decided {
    pub outcome: Outcome,
    /// Its implementer's detail, replacing the detail it started with.
    pub detail: Value,
    /// What the run used, charged to the person the proposal is for.
    pub cost: Vec<Cost>,
}

/// Something that checks proposed versions (see the [module docs](self)).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Check: Send + Sync {
    /// Who registered it: the first part of each of its checks' names, of
    /// ASCII letters, digits, `.`, `_` and `-`.
    fn registrant(&self) -> &str;

    /// Its checks due on `proposal`, running none: none when it has
    /// nothing to say about it.
    ///
    /// # Errors
    /// A refusal of the proposal as it stands (it is answered to the
    /// publish, and nothing is proposed); the content store's.
    async fn due(&self, proposal: &Proposal<'_>) -> Result<Vec<Due>>;

    /// Runs its check `what` (one it said was due) on `proposal`, `detail`
    /// as it said, `started` when the proposal was made (on the store's
    /// clock): a check bounds its own run from it.
    ///
    /// # Errors
    /// Any error refuses the proposal with the error's code.
    async fn run(
        &self,
        proposal: &Proposal<'_>,
        what: &str,
        detail: &Value,
        started: Started,
    ) -> Result<Decided>;
}

/// Whether `s` may be a registrant ([`Check::registrant`]).
#[must_use]
pub fn is_registrant(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_its_registrant_and_what_it_checks() {
        assert_eq!(name("links", "index.html"), "links:index.html");
        assert!(is_registrant("fake.checks-1_a"));
        assert!(!is_registrant(""));
        assert!(!is_registrant("a:b"));
        assert!(!is_registrant(&"a".repeat(65)));
    }

    #[test]
    fn outcomes_are_named_as_check_states_are() {
        assert_eq!(serde_json::to_value(Outcome::Passed).unwrap(), "passed");
        assert_eq!(
            serde_json::to_value(Outcome::Inconclusive).unwrap(),
            "inconclusive"
        );
    }
}
