//! Proposed versions and their checks (`candidates`, `checks`, migration
//! 73; docs/superpowers/specs/2026-12-03-proposed-versions-design.md).
//!
//! - **Every update is proposed.** A publish, a restore and ClaxBot's
//!   `draft.publish` go through [`Store::propose_version_async`],
//!   [`Store::propose_restore_async`] and
//!   [`Store::propose_version_journaled`]: under the artifact's content
//!   lock, each check registered with the store ([`Store::register_check`],
//!   [`clax_core::checks::Check`]) says which of its checks are due on the
//!   proposed version. With none due (always, with no check registered)
//!   the version is made at once, in the same call, and nothing of a
//!   proposal is recorded.
//! - **A candidate** is a proposal kept while its due checks run: its
//!   files' record (every file as a version's `files_json`, and the paths
//!   carried unchanged from the base), the publish's declared fields
//!   (`publish_json`), who proposed it, and through what. Its files are a
//!   branch of the artifact's content
//!   ([`clax_core::content::ContentStore::write_branch`]), beside the
//!   artifact's assets and never in a version's history. Its state is
//!   `checking`, then `published` (the version's own transaction marks it,
//!   [`publish_candidate_in`]) or `refused` ([`Store::refuse_candidate`]),
//!   and it never leaves either.
//! - **A check** is one named part (`<registrant>:<what>`) of a
//!   candidate's checks: `pending`, `running` once it starts, then
//!   `passed`, `failed` or `inconclusive` ([`Store::decide_check`]), with
//!   its implementer's detail and its cost: the metered lines it used and
//!   the credits charged for them to the person the proposal is for. A
//!   check a refused candidate never ran keeps the state it had.
//! - **Settled** outside the content lock ([`Store::settle_candidate_async`]):
//!   each check runs in turn, admitted and charged on its own; the first
//!   that does not pass refuses the candidate (`check_failed`,
//!   `check_inconclusive`); when all pass the candidate is accepted under
//!   the lock: its branch's files, checked against what its row recorded,
//!   become the next version while its base is still the current version
//!   (else `conflict`) and its proposer may still publish (else
//!   `forbidden`, or `run_cancelled` for a ClaxBot run that ended).
//! - **Recorded.** Each change writes its event in its own transaction:
//!   `version.propose` and each check's `check.start` with the candidate,
//!   `check.result` with a decision, `version.refuse` with a refusal, and
//!   `version.publish` naming the candidate. The bodies carry IDs, hashes,
//!   names, outcomes, details and costs, never file contents: a refusal's
//!   detail is kept on the row alone.
//! - **Kept.** Rows are kept as events are; a refused candidate's branch
//!   and detail are dropped [`crate::bot_runs::BOT_DRAFT_KEEP`] after it was
//!   refused ([`Store::prune_refused_candidates_async`]).

use super::Store;
use super::artifacts::{VersionStep, carried_of, check_collisions, put_paths};
use clax_core::ArtifactId;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord, content_manifest_sha256, sha256_hex};
use clax_core::checks::{Check as Checker, Cost, Decided, Due, Outcome, Proposal, ProposalRead};
use clax_core::content::{ContentStore, NewFile, VersionWrite};
use clax_core::model::{Artifact, FileMeta, Version};
use clax_core::publish::{DecodedFile, FileChange, RestoreDeclaration, ValidatedPublish};
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The code of a candidate whose base is no longer the current version
/// when it would be accepted.
pub const REASON_CONFLICT: &str = "conflict";

/// The code of a candidate a check decided `failed`.
pub const REASON_CHECK_FAILED: &str = "check_failed";

/// The code of a candidate a check decided `inconclusive`.
pub const REASON_CHECK_INCONCLUSIVE: &str = "check_inconclusive";

/// The code of a candidate one of whose checks names a registrant no
/// check registered here answers for (it was registered when the
/// candidate was proposed, by a process that is gone).
pub const REASON_CHECK_UNAVAILABLE: &str = "check_unavailable";

/// The code of a candidate whose proposer had no credits left for its
/// next check.
pub const REASON_CREDITS: &str = "credits_exhausted";

/// A candidate's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateState {
    Checking,
    Published,
    Refused,
}

impl CandidateState {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateState::Checking => "checking",
            CandidateState::Published => "published",
            CandidateState::Refused => "refused",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<CandidateState> {
        Ok(match s {
            "checking" => CandidateState::Checking,
            "published" => CandidateState::Published,
            "refused" => CandidateState::Refused,
            other => return Err(bad_text("a candidate state", other)),
        })
    }
}

/// A check's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    /// Due, not started.
    Pending,
    Running,
    Passed,
    Failed,
    Inconclusive,
}

impl CheckState {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CheckState::Pending => "pending",
            CheckState::Running => "running",
            CheckState::Passed => "passed",
            CheckState::Failed => "failed",
            CheckState::Inconclusive => "inconclusive",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<CheckState> {
        Ok(match s {
            "pending" => CheckState::Pending,
            "running" => CheckState::Running,
            "passed" => CheckState::Passed,
            "failed" => CheckState::Failed,
            "inconclusive" => CheckState::Inconclusive,
            other => return Err(bad_text("a check state", other)),
        })
    }

    /// Whether it is decided.
    #[must_use]
    pub fn decided(self) -> bool {
        !matches!(self, CheckState::Pending | CheckState::Running)
    }

    /// Whether it refuses the candidate it is on.
    #[must_use]
    pub fn refuses(self) -> bool {
        matches!(self, CheckState::Failed | CheckState::Inconclusive)
    }

    fn of(o: Outcome) -> CheckState {
        match o {
            Outcome::Passed => CheckState::Passed,
            Outcome::Failed => CheckState::Failed,
            Outcome::Inconclusive => CheckState::Inconclusive,
        }
    }
}

fn bad_text(what: &str, s: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("{what} {s:?}").into(),
    )
}

/// A candidate as the store keeps it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    pub id: String,
    pub artifact_id: String,
    pub base: u32,
    pub state: CandidateState,
    /// The version it became, once published.
    pub version_n: Option<u32>,
    /// Why it was refused, once refused: a refusal code.
    pub reason: Option<String>,
    /// The refusal's detail (`{failed: [names]}` for its checks,
    /// `{current}` for a conflict, and a `message`), until its branch is
    /// dropped.
    pub detail: Option<Value>,
    /// The publish's declared fields, without file bytes.
    pub publish: Value,
    pub files: BTreeMap<String, FileMeta>,
    /// The paths carried unchanged from the base.
    pub carried: Vec<String>,
    pub content_sha256: Option<String>,
    /// Who proposed it (a person key), when a person or their agent did:
    /// whom its checks are charged to.
    pub person: Option<String>,
    pub session_id: Option<String>,
    /// The ClaxBot run (and its step) whose `draft.publish` proposed it.
    pub bot_run: Option<String>,
    pub bot_step: Option<i64>,
    /// Where the proposing call waits for its outcome (a ClaxBot call's
    /// place), as its caller gave it.
    pub call: Option<Value>,
    pub created_at: String,
    pub settled_at: Option<String>,
    /// When its branch and detail were dropped (a refused candidate past
    /// its keeping).
    pub files_dropped_at: Option<String>,
}

/// What a check cost: the metered lines its run used, the credits they
/// came to (thousandths) and whom they were charged to (a person key,
/// and the ClaxBot run charged); nothing charged with no person.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CheckCost {
    pub lines: Vec<Cost>,
    pub credits_milli: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// A check as the store keeps it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub id: String,
    pub artifact_id: String,
    pub candidate_id: String,
    /// `<registrant>:<what>` ([`clax_core::checks::name`]).
    pub name: String,
    pub state: CheckState,
    /// Its implementer's detail.
    pub detail: Value,
    /// What it cost, once decided.
    pub cost: Option<CheckCost>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

impl Check {
    /// Its registrant and what it checks.
    #[must_use]
    pub fn parts(&self) -> (&str, &str) {
        self.name.split_once(':').unwrap_or((&self.name, ""))
    }
}

/// A check to start with a candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct NewCheck {
    pub name: String,
    pub detail: Value,
}

/// A check's decision ([`Store::decide_check`]).
#[derive(Clone, Debug, PartialEq)]
pub struct CheckResult {
    pub state: CheckState,
    pub detail: Value,
    pub cost: CheckCost,
}

/// A candidate to propose.
#[derive(Clone, Debug)]
pub struct NewCandidate {
    pub id: String,
    pub artifact: ArtifactId,
    pub base: u32,
    pub publish: Value,
    pub files: BTreeMap<String, FileMeta>,
    pub carried: Vec<String>,
    pub person: Option<String>,
    pub session_id: Option<String>,
    /// The ClaxBot run and step whose `draft.publish` proposes it.
    pub bot: Option<(String, i64)>,
    pub call: Option<Value>,
    /// Its checks, `pending`.
    pub checks: Vec<NewCheck>,
}

const SELECT_CANDIDATE: &str =
    "SELECT id, artifact_id, base, state, version_n, reason, detail_json,
    publish_json, files_json, carried_json, content_sha256, person, session_id, bot_run,
    bot_step, call_json, created_at, settled_at, files_dropped_at FROM candidates";

const SELECT_CHECK: &str = "SELECT id, artifact_id, candidate_id, name, state, detail_json,
    cost_json, created_at, started_at, ended_at FROM checks";

fn json_col<T: serde::de::DeserializeOwned>(r: &Row<'_>, i: usize) -> rusqlite::Result<T> {
    let text: String = r.get(i)?;
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn opt_json_col<T: serde::de::DeserializeOwned>(
    r: &Row<'_>,
    i: usize,
) -> rusqlite::Result<Option<T>> {
    match r.get::<_, Option<String>>(i)? {
        None => Ok(None),
        Some(_) => json_col(r, i).map(Some),
    }
}

fn row_to_candidate(r: &Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: r.get(0)?,
        artifact_id: r.get(1)?,
        base: r.get(2)?,
        state: CandidateState::parse(&r.get::<_, String>(3)?)?,
        version_n: r.get(4)?,
        reason: r.get(5)?,
        detail: opt_json_col(r, 6)?,
        publish: json_col(r, 7)?,
        files: json_col(r, 8)?,
        carried: json_col(r, 9)?,
        content_sha256: r.get(10)?,
        person: r.get(11)?,
        session_id: r.get(12)?,
        bot_run: r.get(13)?,
        bot_step: r.get(14)?,
        call: opt_json_col(r, 15)?,
        created_at: r.get(16)?,
        settled_at: r.get(17)?,
        files_dropped_at: r.get(18)?,
    })
}

fn row_to_check(r: &Row<'_>) -> rusqlite::Result<Check> {
    Ok(Check {
        id: r.get(0)?,
        artifact_id: r.get(1)?,
        candidate_id: r.get(2)?,
        name: r.get(3)?,
        state: CheckState::parse(&r.get::<_, String>(4)?)?,
        detail: json_col(r, 5)?,
        cost: opt_json_col(r, 6)?,
        created_at: r.get(7)?,
        started_at: r.get(8)?,
        ended_at: r.get(9)?,
    })
}

fn candidate_in(c: &Connection, id: &str) -> Result<Option<Candidate>> {
    Ok(
        c.prepare_cached(&format!("{SELECT_CANDIDATE} WHERE id = ?1"))?
            .query_row(params![id], row_to_candidate)
            .optional()?,
    )
}

fn check_in(c: &Connection, id: &str) -> Result<Option<Check>> {
    Ok(c.prepare_cached(&format!("{SELECT_CHECK} WHERE id = ?1"))?
        .query_row(params![id], row_to_check)
        .optional()?)
}

fn checks_of_in(c: &Connection, candidate: &str) -> Result<Vec<Check>> {
    let mut stmt = c.prepare_cached(&format!(
        "{SELECT_CHECK} WHERE candidate_id = ?1 ORDER BY seq"
    ))?;
    let rows = stmt
        .query_map(params![candidate], row_to_check)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The `files` member of a candidate record: each file's `sha256:` hash,
/// size and type.
fn files_body(files: &BTreeMap<String, FileMeta>) -> serde_json::Map<String, Value> {
    files
        .iter()
        .map(|(path, m)| {
            (
                path.clone(),
                json!({
                    "sha256": m.sha256.as_ref().map(|h| format!("sha256:{h}")),
                    "size": m.size,
                    "content_type": m.content_type,
                }),
            )
        })
        .collect()
}

impl Store {
    /// Registers `check`, which decides this store's proposed versions
    /// from now on ([`clax_core::checks`]). A check registered under the
    /// same registrant replaces it.
    ///
    /// # Panics
    /// When its registrant is not one ([`clax_core::checks::is_registrant`]).
    pub fn register_check(&self, check: Arc<dyn Checker>) {
        assert!(
            clax_core::checks::is_registrant(check.registrant()),
            "a check's registrant is ASCII letters, digits, '.', '_' and '-'"
        );
        let mut checks = self.checks.write().unwrap_or_else(|e| e.into_inner());
        checks.retain(|c| c.registrant() != check.registrant());
        checks.push(check);
    }

    /// The checks registered with the store.
    fn registered_checks(&self) -> Vec<Arc<dyn Checker>> {
        self.checks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Proposes `new` (see the [module docs](self)): its row,
    /// `version.propose`, and each of its checks with `check.start`, in one
    /// transaction.
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact; `Conflict` when its
    /// base is not the current version; the store's.
    pub fn propose_candidate(
        &self,
        ctx: &AuditCtx,
        new: NewCandidate,
    ) -> Result<(Candidate, Vec<Check>)> {
        self.propose_candidate_guarded(ctx, new, &|_| Ok(()))
    }

    /// [`Store::propose_candidate`], `guard` run first in its transaction
    /// (a ClaxBot run's right to publish, `crate::bot_runs::Guard`).
    ///
    /// # Errors
    /// [`Store::propose_candidate`]'s; `guard`'s.
    pub(crate) fn propose_candidate_guarded(
        &self,
        ctx: &AuditCtx,
        new: NewCandidate,
        guard: crate::bot_runs::Guard<'_>,
    ) -> Result<(Candidate, Vec<Check>)> {
        let content_sha256 = content_manifest_sha256(&new.files);
        self.with_tx(|tx| {
            guard(&crate::bot_runs::Tx(tx))?;
            let current: u32 = tx
                .query_row(
                    "SELECT current_version FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                    params![new.artifact.as_str()],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(CoreError::NotFound)?;
            if current != new.base {
                return Err(CoreError::Conflict { current });
            }
            let now = self.now();
            tx.execute(
                "INSERT INTO candidates (id, artifact_id, base, state, publish_json, files_json,
                    carried_json, content_sha256, person, session_id, bot_run, bot_step,
                    call_json, created_at, seq)
                 VALUES (?1, ?2, ?3, 'checking', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                    (SELECT COALESCE(MAX(seq), 0) + 1 FROM candidates))",
                params![
                    new.id,
                    new.artifact.as_str(),
                    new.base,
                    new.publish.to_string(),
                    serde_json::to_string(&new.files).expect("serialisable map"),
                    serde_json::to_string(&new.carried).expect("serialisable list"),
                    content_sha256,
                    new.person,
                    new.session_id,
                    new.bot.as_ref().map(|b| b.0.as_str()),
                    new.bot.as_ref().map(|b| b.1),
                    new.call.as_ref().map(Value::to_string),
                    now
                ],
            )?;
            let mut rec = AuditRecord::new(AuditKind::VersionPropose, now.as_str())
                .with("candidate", new.id.as_str())
                .with("base", new.base)
                .with("files", files_body(&new.files))
                .with("content_sha256", content_sha256.clone())
                .with("person", new.person.clone());
            if let Some(s) = &new.session_id {
                rec = rec.with("session", s.as_str());
            }
            if let Some((run, _)) = &new.bot {
                rec = rec.with("run", run.as_str());
            }
            rec.ids.artifact = Some(new.artifact.as_str().to_string());
            self.record_audit(tx, ctx, rec)?;
            let mut checks = Vec::with_capacity(new.checks.len());
            for c in &new.checks {
                checks.push(self.start_check_in(tx, ctx, &new.artifact, &new.id, c, &now)?);
            }
            let cand = candidate_in(tx, &new.id)?.ok_or(CoreError::NotFound)?;
            Ok((cand, checks))
        })
    }

    fn start_check_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        ctx: &AuditCtx,
        artifact: &ArtifactId,
        candidate: &str,
        new: &NewCheck,
        now: &str,
    ) -> Result<Check> {
        if new.name.len() > clax_core::checks::MAX_NAME || !new.name.contains(':') {
            return Err(CoreError::invalid(
                "invalid_check",
                format!("'{}' is not a check's name", new.name),
            ));
        }
        let id = clax_core::new_ulid();
        tx.execute(
            "INSERT INTO checks (id, artifact_id, candidate_id, name, state, detail_json,
                created_at, seq)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6,
                (SELECT COALESCE(MAX(seq), 0) + 1 FROM checks))",
            params![
                id,
                artifact.as_str(),
                candidate,
                new.name,
                new.detail.to_string(),
                now
            ],
        )?;
        let check = check_in(tx, &id)?.ok_or(CoreError::NotFound)?;
        let mut rec = AuditRecord::new(AuditKind::CheckStart, now)
            .with("check", check.id.as_str())
            .with("candidate", candidate)
            .with("name", new.name.as_str())
            .with("detail", new.detail.clone());
        rec.ids.artifact = Some(artifact.as_str().to_string());
        self.record_audit(tx, ctx, rec)?;
        Ok(check)
    }

    /// Marks the pending check `id` running. A check that is not pending
    /// is answered as it is.
    ///
    /// # Errors
    /// `NotFound` for an unknown check; the store's.
    pub fn run_check(&self, id: &str) -> Result<Check> {
        self.with_tx(|tx| {
            tx.execute(
                "UPDATE checks SET state = 'running', started_at = ?2
                 WHERE id = ?1 AND state = 'pending'",
                params![id, self.now()],
            )?;
            check_in(tx, id)?.ok_or(CoreError::NotFound)
        })
    }

    /// Decides the check `id`, pending or running, as `result`, recording
    /// `check.result`. A check decided already is answered as it is, and
    /// nothing is recorded.
    ///
    /// # Errors
    /// `NotFound` for an unknown check; `invalid_args` for a result whose
    /// state is not a decision; the store's.
    pub fn decide_check(&self, ctx: &AuditCtx, id: &str, result: &CheckResult) -> Result<Check> {
        if !result.state.decided() {
            return Err(CoreError::invalid(
                "invalid_args",
                "a check is decided passed, failed or inconclusive",
            ));
        }
        self.with_tx(|tx| {
            let now = self.now();
            self.decide_check_in(tx, ctx, id, result, &now)
        })
    }

    fn decide_check_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        ctx: &AuditCtx,
        id: &str,
        result: &CheckResult,
        now: &str,
    ) -> Result<Check> {
        let check = check_in(tx, id)?.ok_or(CoreError::NotFound)?;
        if check.state.decided() {
            return Ok(check);
        }
        tx.execute(
            "UPDATE checks SET state = ?2, detail_json = ?3, cost_json = ?4,
                started_at = COALESCE(started_at, ?5), ended_at = ?5
             WHERE id = ?1",
            params![
                id,
                result.state.as_str(),
                result.detail.to_string(),
                serde_json::to_string(&result.cost).expect("serialisable cost"),
                now
            ],
        )?;
        let mut rec = AuditRecord::new(AuditKind::CheckResult, now)
            .with("check", check.id.as_str())
            .with("candidate", check.candidate_id.as_str())
            .with("name", check.name.as_str())
            .with("outcome", result.state.as_str())
            .with("detail", result.detail.clone())
            .with(
                "cost",
                serde_json::to_value(&result.cost).expect("serialisable cost"),
            );
        rec.ids.artifact = Some(check.artifact_id.clone());
        self.record_audit(tx, ctx, rec)?;
        check_in(tx, id)?.ok_or(CoreError::NotFound)
    }

    /// Refuses the checking candidate `id` for `reason` (a refusal code)
    /// with `detail`, recording `version.refuse` naming the checks that
    /// refused it; `current` is the version that was current, for a
    /// conflict. Its checks not decided keep their state. A candidate
    /// settled already is answered as it is, and nothing is recorded.
    ///
    /// # Errors
    /// `NotFound` for an unknown candidate; the store's.
    pub fn refuse_candidate(
        &self,
        ctx: &AuditCtx,
        id: &str,
        reason: &str,
        detail: Option<&Value>,
        current: Option<u32>,
    ) -> Result<Candidate> {
        self.refuse_candidate_answering(ctx, id, reason, detail, current, None)
    }

    /// [`Store::refuse_candidate`], answering the ClaxBot call that
    /// proposed it, in the same transaction, with what `failure` gives
    /// for the refused candidate ([`answer_call_in`]).
    fn refuse_candidate_answering(
        &self,
        ctx: &AuditCtx,
        id: &str,
        reason: &str,
        detail: Option<&Value>,
        current: Option<u32>,
        failure: Option<&CallFailure>,
    ) -> Result<Candidate> {
        self.with_tx(|tx| {
            let cand = candidate_in(tx, id)?.ok_or(CoreError::NotFound)?;
            if cand.state != CandidateState::Checking {
                return Ok(cand);
            }
            let now = self.now();
            let failed: Vec<String> = checks_of_in(tx, id)?
                .into_iter()
                .filter(|c| c.state.refuses())
                .map(|c| c.name)
                .collect();
            tx.execute(
                "UPDATE candidates SET state = 'refused', reason = ?2, detail_json = ?3,
                    settled_at = ?4 WHERE id = ?1",
                params![id, reason, detail.map(Value::to_string), now],
            )?;
            let mut rec = AuditRecord::new(AuditKind::VersionRefuse, now.as_str())
                .with("candidate", id)
                .with("base", cand.base)
                .with("reason", reason)
                .with("failed", failed);
            if let Some(n) = current {
                rec = rec.with("current", n);
            }
            rec.ids.artifact = Some(cand.artifact_id.clone());
            self.record_audit(tx, ctx, rec)?;
            let refused = candidate_in(tx, id)?.ok_or(CoreError::NotFound)?;
            if let Some(failure) = failure {
                answer_call_in(tx, &refused, false, failure(&refused), &now)?;
            }
            Ok(refused)
        })
    }

    /// Whom candidate `id`'s settling is recorded as: the actor, channel,
    /// git state and tool call its `version.propose` was recorded under,
    /// so its checks' decisions, its `version.publish` and its
    /// `version.refuse` are attributed as its proposal was. A candidate
    /// whose proposal is not in the journal reads as an unknown actor
    /// (`anonymous`), never as the owner or Clax.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_ctx(&self, id: &str) -> Result<AuditCtx> {
        let row: Option<(String, String)> = self.with_read(|c| {
            Ok(c.query_row(
                "SELECT e.actor, e.body FROM audit_events e
                 JOIN candidates c ON c.artifact_id = e.artifact_id
                 WHERE c.id = ?1 AND e.kind = 'version.propose'
                   AND json_extract(e.body, '$.candidate') = ?1
                 ORDER BY e.seq LIMIT 1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?;
        let unknown = AuditCtx {
            actor: clax_core::audit::Actor::Anonymous,
            ..AuditCtx::DAEMON
        };
        let Some((actor, body)) = row else {
            return Ok(unknown);
        };
        let body: serde_json::Map<String, Value> = serde_json::from_str(&body).unwrap_or_default();
        let Ok(actor) = serde_json::from_str(&actor) else {
            return Ok(unknown);
        };
        let field = |k: &str| body.get(k).cloned();
        let git = match (field("git"), field("git_capture")) {
            (Some(g), _) => serde_json::from_value(g)
                .map(clax_core::gitctx::GitField::Ok)
                .unwrap_or_default(),
            (None, Some(Value::String(c))) => clax_core::gitctx::CAPTURE_OUTCOMES
                .iter()
                .find(|o| **o == c)
                .map(|o| clax_core::gitctx::GitField::Capture(o))
                .unwrap_or_default(),
            _ => clax_core::gitctx::GitField::Absent,
        };
        Ok(AuditCtx {
            actor,
            via: field("via")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or(clax_core::audit::Via::Daemon),
            git,
            call: field("call").and_then(|v| serde_json::from_value(v).ok()),
        })
    }

    /// The candidate `id`.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate(&self, id: &str) -> Result<Option<Candidate>> {
        self.with_read(|c| candidate_in(c, id))
    }

    /// The candidate a ClaxBot call proposed at the journal place `seq`
    /// of step `step` of run `run`, when there is one.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_at_place(&self, run: &str, step: i64, seq: i64) -> Result<Option<Candidate>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CANDIDATE} WHERE bot_run = ?1 AND bot_step = ?2 ORDER BY seq"
            ))?;
            let rows = stmt
                .query_map(params![run, step], row_to_candidate)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .find(|cand| cand.call.as_ref().and_then(|v| v["seq"].as_i64()) == Some(seq)))
        })
    }

    /// The candidate proposed at `entry`'s journal place (its run, step
    /// and `seq`), when an earlier attempt of the step proposed one.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_at_call(
        &self,
        entry: &crate::bot_runs::CallEntry,
    ) -> Result<Option<Candidate>> {
        self.candidate_at_place(entry.run_id(), entry.step_n(), entry.seq())
    }

    /// The newest candidate of `artifact` that agent token `grant`'s
    /// publish keyed `key` proposed (its declared `publish_key`), when one
    /// did: what a publish sent again with that key names.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_of_key(
        &self,
        artifact: &ArtifactId,
        grant: &str,
        key: &str,
    ) -> Result<Option<Candidate>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(&format!(
                "{SELECT_CANDIDATE} WHERE artifact_id = ?1
                   AND json_extract(publish_json, '$.publish_key[0]') = ?2
                   AND json_extract(publish_json, '$.publish_key[1]') = ?3
                 ORDER BY seq DESC LIMIT 1"
            ))?
            .query_row(params![artifact.as_str(), grant, key], row_to_candidate)
            .optional()?)
        })
    }

    /// The candidates of `artifact`, newest first.
    ///
    /// # Errors
    /// The store's.
    pub fn candidates_of(&self, artifact: &ArtifactId) -> Result<Vec<Candidate>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CANDIDATE} WHERE artifact_id = ?1 ORDER BY seq DESC"
            ))?;
            let rows = stmt
                .query_map(params![artifact.as_str()], row_to_candidate)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// A page of the candidates of `artifact`, newest first: at most
    /// `limit` proposed before candidate `before` (from the newest, with
    /// none), only those still checking or refused with their files kept
    /// when `kept`; and the ID to page on from, when more follow.
    ///
    /// # Errors
    /// The store's.
    pub fn candidates_page(
        &self,
        artifact: &ArtifactId,
        before: Option<&str>,
        limit: usize,
        kept: bool,
    ) -> Result<(Vec<Candidate>, Option<String>)> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CANDIDATE} WHERE artifact_id = ?1
                   AND (?2 IS NULL OR seq < (SELECT seq FROM candidates WHERE id = ?2))
                   AND (NOT ?3 OR state = 'checking'
                        OR (state = 'refused' AND files_dropped_at IS NULL))
                 ORDER BY seq DESC LIMIT ?4"
            ))?;
            let mut rows = stmt
                .query_map(
                    params![
                        artifact.as_str(),
                        before,
                        kept,
                        i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX)
                    ],
                    row_to_candidate,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next = (rows.len() > limit).then(|| {
                rows.truncate(limit);
                rows.last().map(|r| r.id.clone())
            });
            Ok((rows, next.flatten()))
        })
    }

    /// The checks of each of `ids`, in one query, in the order they were
    /// made.
    ///
    /// # Errors
    /// The store's.
    pub fn checks_of_candidates(&self, ids: &[&str]) -> Result<BTreeMap<String, Vec<Check>>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CHECK} WHERE candidate_id IN (SELECT value FROM json_each(?1))
                 ORDER BY seq"
            ))?;
            let mut out: BTreeMap<String, Vec<Check>> = BTreeMap::new();
            for k in stmt.query_map(
                params![serde_json::to_string(ids).expect("names")],
                row_to_check,
            )? {
                let k = k?;
                out.entry(k.candidate_id.clone()).or_default().push(k);
            }
            Ok(out)
        })
    }

    /// Every candidate still checking, oldest first: what a checker picks
    /// up again after a restart.
    ///
    /// # Errors
    /// The store's.
    pub fn checking_candidates(&self) -> Result<Vec<Candidate>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CANDIDATE} WHERE state = 'checking' ORDER BY seq"
            ))?;
            let rows = stmt
                .query_map([], row_to_candidate)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Whether any candidate is still checking.
    ///
    /// # Errors
    /// The store's.
    pub fn any_candidate_checking(&self) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM candidates WHERE state = 'checking')",
            )?
            .query_row([], |r| r.get(0))?)
        })
    }

    /// The checks of candidate `id`, in the order they were made.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_checks(&self, id: &str) -> Result<Vec<Check>> {
        self.with_read(|c| checks_of_in(c, id))
    }

    /// Drops the branch and detail of every candidate refused more than
    /// [`crate::bot_runs::BOT_DRAFT_KEEP`] ago, the time an unpublished
    /// ClaxBot draft is kept ([`Store::drop_refused_candidates`]); its row
    /// and events stay. Answers how many it dropped. A branch that could not
    /// be dropped is logged and left: its row says it is gone, so nothing
    /// reads it again.
    ///
    /// # Errors
    /// The store's.
    pub async fn prune_refused_candidates_async(&self) -> Result<usize> {
        let keep = chrono::Duration::from_std(super::bot_runs::BOT_DRAFT_KEEP)
            .unwrap_or(chrono::Duration::MAX);
        let before = clax_core::time::stamp(self.now_utc() - keep);
        let dropped = self.drop_refused_candidates(&before)?;
        for (aid, id) in &dropped {
            let Ok(artifact) = ArtifactId::parse(aid) else {
                continue;
            };
            if let Err(e) = self.content.drop_branch(&artifact, id).await {
                tracing::warn!(artifact = aid.as_str(), candidate = id.as_str(), error = %e, "could not drop a refused candidate's branch");
            }
        }
        Ok(dropped.len())
    }

    /// Drops the detail of every candidate refused at or before `before`
    /// whose branch is still kept, marking it dropped, and answers each
    /// one's artifact and ID: the caller drops their branches.
    ///
    /// # Errors
    /// The store's.
    pub fn drop_refused_candidates(&self, before: &str) -> Result<Vec<(String, String)>> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare_cached(
                "UPDATE candidates SET detail_json = NULL, files_dropped_at = ?2
                 WHERE state = 'refused' AND settled_at <= ?1 AND files_dropped_at IS NULL
                 RETURNING artifact_id, id",
            )?;
            let rows = stmt
                .query_map(params![before, self.now()], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }
}

/// The error a caller that waited on `cand`, a refused candidate, is
/// answered with: `conflict` with the current version, or the refusal's
/// code with its message (and its detail's other members, such as the
/// names of the checks that refused it).
#[must_use]
pub fn refusal_error(cand: &Candidate) -> CoreError {
    let reason = cand.reason.as_deref().unwrap_or("internal");
    let mut detail = match &cand.detail {
        Some(Value::Object(m)) => m.clone(),
        _ => serde_json::Map::new(),
    };
    let message = match detail.remove("message") {
        Some(Value::String(m)) => m,
        _ => format!("candidate {} was refused: {reason}", cand.id),
    };
    if reason == REASON_CONFLICT {
        let current = detail
            .get("current")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(cand.base);
        return CoreError::Conflict { current };
    }
    let code: &'static str = match reason {
        REASON_CHECK_FAILED => REASON_CHECK_FAILED,
        REASON_CHECK_INCONCLUSIVE => REASON_CHECK_INCONCLUSIVE,
        REASON_CHECK_UNAVAILABLE => REASON_CHECK_UNAVAILABLE,
        REASON_CREDITS => REASON_CREDITS,
        REASON_CHANGED => REASON_CHANGED,
        REASON_WITHDRAWN => REASON_WITHDRAWN,
        "call_answered" => "call_answered",
        "push_refused" => "push_refused",
        "version_present" => "version_present",
        "repo_unavailable" => "repo_unavailable",
        "forbidden" => "forbidden",
        _ => "internal",
    };
    let message = match detail.get("failed").and_then(Value::as_array) {
        Some(names) if !names.is_empty() => {
            let names: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
            format!("{message} (checks: {})", names.join(", "))
        }
        _ => message,
    };
    CoreError::invalid(code, message)
}

/// Marks the checking candidate `id` of `artifact` published as version
/// `n`, in that version's own transaction `tx`.
///
/// # Errors
/// `Conflict` when it is not a checking candidate of `artifact` (another
/// settled it first); the store's.
pub(crate) fn publish_candidate_in(
    tx: &rusqlite::Transaction<'_>,
    artifact: &ArtifactId,
    id: &str,
    n: u32,
    now: &str,
) -> Result<()> {
    let changed = tx.execute(
        "UPDATE candidates SET state = 'published', version_n = ?3, settled_at = ?4
         WHERE id = ?1 AND artifact_id = ?2 AND state = 'checking'",
        params![id, artifact.as_str(), n, now],
    )?;
    if changed == 0 {
        return Err(CoreError::Conflict {
            current: n.saturating_sub(1),
        });
    }
    Ok(())
}

/// What a ClaxBot call that proposes a version came to
/// ([`Store::propose_version_journaled`]).
#[derive(Debug)]
pub enum BotProposed {
    /// The call's answer, journaled at its place: the version, published
    /// now or earlier.
    Journaled(crate::bot_runs::Journaled),
    /// A candidate at the call's place, still checking: the call waits on
    /// it, and its settling answers the call.
    Checking(Box<Candidate>),
}

/// What the ClaxBot call that proposed a refused candidate is answered
/// (`{code, message}`, as a run's journal keeps a failure): given by the
/// run loop's host, which words a refusal for scripts
/// ([`Store::settle_candidate_async`]).
pub type CallFailure = dyn Fn(&Candidate) -> Value + Send + Sync;

/// A refused candidate's call answer with no wording of the host's: its
/// reason as the code and its detail's message.
#[must_use]
pub fn plain_failure(cand: &Candidate) -> Value {
    json!({
        "code": cand.reason.as_deref().unwrap_or("internal"),
        "message": cand.detail.as_ref().and_then(|d| d["message"].as_str()).unwrap_or(""),
    })
}

/// The place of the ClaxBot call `entry` as a candidate keeps it
/// (`call_json`): `seq`, `attempt`, `op` and `args_hash`, what its
/// answer's journal row is written with ([`answer_call_in`]).
#[must_use]
pub fn call_place(entry: &crate::bot_runs::CallEntry) -> Value {
    json!({
        "seq": entry.seq(),
        "attempt": entry.attempt(),
        "op": entry.op(),
        "args_hash": entry.args_hash(),
    })
}

/// The journal place the ClaxBot call that proposed `cand` waits at: its
/// run, step and `seq`.
fn call_of(cand: &Candidate) -> Option<(&str, i64, i64)> {
    Some((
        cand.bot_run.as_deref()?,
        cand.bot_step?,
        cand.call.as_ref()?["seq"].as_i64()?,
    ))
}

/// Whether the journal holds a row at the place of the call that
/// proposed `cand`: answered by someone else before it settled (the run
/// loop's refusal of a wait past its limits), so its settling may not
/// answer it otherwise.
fn call_answered_in(c: &Connection, cand: &Candidate) -> Result<bool> {
    match call_of(cand) {
        Some((run, step, seq)) => crate::bot_runs::journal_holds(c, run, step, seq),
        None => Ok(false),
    }
}

/// Journals `ok` and `result` at the place of the ClaxBot call that
/// proposed `cand`, on `c` at `now`, and makes its run due, unparking it
/// (as `Store::answer_call` does for a host's answer); whether it did.
/// Nothing is written for a candidate no call proposed, a run that has
/// ended or whose open step is not the call's, or a place the journal
/// holds already.
fn answer_call_in(
    c: &Connection,
    cand: &Candidate,
    ok: bool,
    result: Value,
    now: &str,
) -> Result<bool> {
    let (Some((run, step, seq)), Some(call)) = (call_of(cand), cand.call.as_ref()) else {
        return Ok(false);
    };
    let open = match crate::bot_runs::run_in(c, run)? {
        Some(r) if !r.status.is_terminal() => crate::bot_runs::open_step_in(c, run)?,
        _ => None,
    };
    if open.is_none_or(|s| s.n != step) || crate::bot_runs::journal_holds(c, run, step, seq)? {
        return Ok(false);
    }
    let text = |k: &str| call[k].as_str().unwrap_or_default().to_string();
    let entry = crate::bot_runs::CallEntry {
        run_id: run.to_string(),
        step_n: step,
        seq,
        attempt: call["attempt"].as_i64().unwrap_or(1),
        op: text("op"),
        args_hash: text("args_hash"),
        ok,
        result,
    };
    crate::bot_runs::insert_call(c, &entry, now)?;
    crate::bot_runs::unpark_in(c, run, now)?;
    c.execute(
        "UPDATE bot_runs SET due_at = NULL WHERE id = ?1",
        params![run],
    )?;
    Ok(true)
}

/// What settles a candidate once it is proposed
/// ([`Store::set_candidate_runner`]): called with the artifact and the
/// candidate's ID after the proposal's transaction and the content lock.
pub type Runner = Arc<dyn Fn(&ArtifactId, &str) + Send + Sync>;

/// What a proposal came to ([`Store::propose_version_async`]).
#[derive(Debug)]
pub enum Proposed {
    /// Nothing had to be checked, or the candidate was settled in the
    /// call and published: the version is made.
    Published(Box<Artifact>, Version),
    /// A candidate, checking, with its checks.
    Checking(Candidate, Vec<Check>),
}

/// What settling a candidate came to ([`Store::settle_candidate_async`]).
#[derive(Debug)]
pub enum Settled {
    /// Its checks passed and its base was current: the version it became.
    Published(Box<(Candidate, Artifact, Version)>),
    /// Refused, or settled before.
    Refused(Candidate),
    /// Settled before as published.
    Already(Candidate),
}

/// The fields a publish declares beside its files, as a candidate keeps
/// them (`publish_json`) until it is accepted.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Declared {
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub label: Option<String>,
    pub note: Option<String>,
    pub capabilities: Option<Value>,
    pub addresses: Vec<String>,
    pub working_threads: Vec<String>,
    pub person: Option<String>,
    pub by_page: bool,
    pub hidden: Vec<String>,
    /// The agent token's grant and idempotency key.
    pub publish_key: Option<(String, String)>,
    /// The root contract the publish declares, in its wire form
    /// (`clax@1.0`; [`ValidatedPublish::contract`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<String>,
    /// [`ValidatedPublish::rendered_manifest`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rendered_manifest: bool,
    /// The version a proposed restore restores: its version is served, and
    /// stored, under the root its restored `clax.json` names, legacy
    /// included ([`VersionStep::Candidate`]'s `restored`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_from: Option<u32>,
}

impl Declared {
    /// What `p` declares beside its files.
    #[must_use]
    pub fn of(p: &ValidatedPublish) -> Declared {
        Declared {
            title: p.title.clone(),
            description: p.description.clone(),
            icon: p.icon.clone(),
            label: p.label.clone(),
            note: p.note.clone(),
            capabilities: p.capabilities.clone(),
            addresses: p.addresses.clone(),
            working_threads: p.working_threads.clone(),
            person: p.person.clone(),
            by_page: p.by_page,
            hidden: p.hidden.clone(),
            publish_key: p
                .publish_key
                .as_ref()
                .map(|k| (k.grant_id.clone(), k.key.clone())),
            contract: p.contract.map(clax_core::contract::root_wire),
            rendered_manifest: p.rendered_manifest,
            restored_from: None,
        }
    }

    /// As JSON.
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("serialisable")
    }

    /// The publish of `files` on version `base` it declares.
    fn into_publish(self, files: BTreeMap<String, FileChange>, base: u32) -> ValidatedPublish {
        ValidatedPublish {
            title: self.title,
            description: self.description,
            icon: self.icon,
            label: self.label,
            if_version: Some(base),
            capabilities: self.capabilities,
            contract: self
                .contract
                .as_deref()
                .and_then(clax_core::contract::parse_root),
            files,
            rendered_manifest: self.rendered_manifest,
            warnings: Vec::new(),
            note: self.note,
            note_truncated: false,
            addresses: self.addresses,
            working_threads: self.working_threads,
            person: self.person,
            by_page: self.by_page,
            hidden: self.hidden,
            step: None,
            publish_key: self
                .publish_key
                .map(|(grant_id, key)| clax_core::publish::PublishKey { grant_id, key }),
        }
    }
}

/// The files of a candidate, read from its branch.
struct BranchRead<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    branch: &'a str,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ProposalRead for BranchRead<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.content
            .read_branch_file(self.id, self.branch, path)
            .await
    }
}

/// The files of a proposal not yet kept: those its publish puts, and
/// those it carries read from its base version.
struct PublishRead<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    base: u32,
    p: &'a ValidatedPublish,
    carried: &'a [String],
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ProposalRead for PublishRead<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        if let Some(FileChange::Put(f)) = self.p.files.get(path) {
            return Ok(Some(f.bytes.clone()));
        }
        if self.carried.iter().any(|c| c == path) {
            return self.content.read_file(self.id, self.base, path).await;
        }
        Ok(None)
    }
}

/// The refusal of a candidate whose proposing ClaxBot call the journal
/// answered otherwise before it settled.
fn call_answered() -> CoreError {
    CoreError::invalid(
        "call_answered",
        "the call that proposed it was answered before its checks ended, so it is not published",
    )
}

/// The code of a candidate withdrawn because the ClaxBot run whose
/// `draft.publish` proposed it was cancelled, or ended, while it waited.
pub const REASON_WITHDRAWN: &str = "run_cancelled";

/// The refusal of a candidate whose run was cancelled or ended.
fn withdrawn(run: &str) -> CoreError {
    CoreError::invalid(
        REASON_WITHDRAWN,
        format!(
            "the run {run} that proposed it was cancelled or ended before its checks did, so it is not published"
        ),
    )
}

/// That whoever proposed `cand` may still publish artifact `aid`, read on
/// `c` (in the transaction that would publish it, so a revoke or a cancel
/// committed before it is seen). A ClaxBot run's candidate: its run has
/// not been cancelled or ended (else [`REASON_WITHDRAWN`]) and the person
/// it acts for may still write the artifact, as its `draft.publish` was
/// guarded ([`Store::check_bot_write_in`]). Any other: its proposer stands
/// as a pusher does at the moment its commit is recorded
/// ([`crate::pushes::standing_in`]); else `forbidden`.
fn may_still_publish_in(
    store: &Store,
    c: &Connection,
    aid: &ArtifactId,
    cand: &Candidate,
) -> Result<()> {
    if let Some(run_id) = &cand.bot_run {
        let run = crate::bot_runs::run_in(c, run_id)?.ok_or_else(|| withdrawn(run_id))?;
        if run.status.is_terminal() || run.status == crate::bot_runs::RunStatus::Stopping {
            return Err(withdrawn(run_id));
        }
        return store.check_bot_write_in(
            &crate::bot_runs::Tx(c),
            &run.person,
            run.agent_grant.as_deref(),
            Some(aid.as_str()),
            clax_core::rights::RightType::Artifacts,
            "update",
        );
    }
    // A person key: the owner's is no viewer's public ID.
    let proposer = clax_core::content::Pusher {
        person: cand.person.clone().filter(|p| p != crate::roles::OWNER),
        session_id: cand.session_id.clone(),
    };
    match crate::pushes::standing_in(c, aid.as_str(), &proposer)? {
        crate::pushes::Standing::Allowed { .. } => Ok(()),
        crate::pushes::Standing::Refused(why) => Err(CoreError::invalid(
            "forbidden",
            format!(
                "whoever proposed it may no longer publish this artifact ({why}), so it is not published"
            ),
        )),
    }
}

/// The code of a candidate whose branch, when it would be accepted, does
/// not hold the files its row recorded at proposal.
pub const REASON_CHANGED: &str = "candidate_changed";

/// The refusal of candidate `id`, whose branch's `path` is not the file
/// its row records.
fn candidate_changed(id: &str, path: &str) -> CoreError {
    CoreError::invalid(
        REASON_CHANGED,
        format!(
            "candidate {id}'s {path} is not the file it was proposed with, so it is not published"
        ),
    )
}

/// The code and detail a candidate is refused with for `e`, an error of
/// its acceptance or its checks, and the current version for a conflict.
fn refusal_of(e: &CoreError) -> (String, Value, Option<u32>) {
    match e {
        CoreError::Conflict { current } => (
            REASON_CONFLICT.to_string(),
            json!({"current": current, "message": e.to_string()}),
            Some(*current),
        ),
        CoreError::Invalid { code, message } => {
            ((*code).to_string(), json!({"message": message}), None)
        }
        other => (
            "internal".to_string(),
            json!({"message": other.to_string()}),
            None,
        ),
    }
}

/// A ClaxBot call that proposes a version: its journal entry and the
/// guard its write runs under ([`Store::propose_version_journaled`]).
#[derive(Clone, Copy)]
struct BotCall<'a> {
    entry: &'a crate::bot_runs::CallEntry,
    guard: crate::bot_runs::Guard<'a>,
}

/// What [`Store::propose_with`] made.
enum Made {
    /// The version, and a ClaxBot call's journal entry.
    Published(Box<Artifact>, Version, Option<crate::bot_runs::Journaled>),
    Checking(Candidate, Vec<Check>),
}

impl Store {
    /// Installs `runner`, which settles each candidate proposed here
    /// ([`Store::propose_version_async`]); with none installed, a
    /// candidate is settled in the call that proposed it. Replaces any
    /// earlier one.
    pub fn set_candidate_runner(&self, runner: Runner) {
        *self
            .candidate_runner
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(runner);
    }

    /// Hands every candidate still checking to the runner installed
    /// again, as a Worker's alarm settles those due: a candidate whose
    /// settling failed (its refusal could not be recorded, a read of it
    /// failed) is settled by a later call instead of staying checking
    /// until the process restarts. A runner settles a candidate once at a
    /// time (`clax_server::candidates::Checker::start`), so one being
    /// settled now is not started again. Answers how many it handed over;
    /// none with no runner installed.
    ///
    /// # Errors
    /// The store's.
    pub fn resume_checking_candidates(&self) -> Result<usize> {
        let Some(runner) = self.candidate_runner() else {
            return Ok(0);
        };
        let left = self.checking_candidates()?;
        for c in &left {
            if let Ok(aid) = ArtifactId::parse(&c.artifact_id) {
                runner(&aid, &c.id);
            }
        }
        Ok(left.len())
    }

    /// The runner installed, when one is.
    fn candidate_runner(&self) -> Option<Runner> {
        self.candidate_runner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Proposes `p` as the next version of `id` (see the [module
    /// docs](self)): with no check registered, exactly
    /// [`Store::publish_version_async`]. Else, under the artifact's
    /// content lock, the checks due on it are asked for: with none, the
    /// version is made at once; with some, its files are written as a
    /// branch of the artifact's content, off the current version, and it
    /// is recorded as a candidate with those checks, handed to the runner
    /// once the lock is let go ([`Store::set_candidate_runner`]), or with
    /// none installed settled before this returns.
    ///
    /// # Errors
    /// [`Store::publish_version_async`]'s; a check's refusal of the
    /// proposal as it stands ([`clax_core::checks::Check::due`]); with no
    /// runner, the candidate's refusal ([`refusal_error`]).
    pub async fn propose_version_async(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<Proposed> {
        if self.registered_checks().is_empty() {
            return self
                .publish_version_async(ctx, id, p, session_id)
                .await
                .map(|(a, v)| Proposed::Published(Box::new(a), v));
        }
        match self
            .propose_with(ctx, id, p, session_id, None, None)
            .await?
        {
            Made::Published(a, v, _) => Ok(Proposed::Published(a, v)),
            Made::Checking(c, checks) => self.hand_over(ctx, c, checks).await,
        }
    }

    /// Proposes restoring version `n` of `id` over `if_version` with
    /// `declaration`, as [`Store::propose_version_async`] proposes a
    /// publish of the same files: with no check registered, exactly
    /// [`Store::restore_version_declaring_async`]; with checks due, a
    /// candidate, whose `version.publish` names it rather than the
    /// version restored.
    ///
    /// # Errors
    /// [`Store::restore_version_declaring_async`]'s and
    /// [`Store::propose_version_async`]'s.
    pub async fn propose_restore_async(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        n: u32,
        if_version: u32,
        session_id: Option<&str>,
        declaration: RestoreDeclaration,
    ) -> Result<Proposed> {
        if self.registered_checks().is_empty() {
            return self
                .restore_version_declaring_async(ctx, id, n, if_version, session_id, declaration)
                .await
                .map(|(a, v)| Proposed::Published(Box::new(a), v));
        }
        let (p, unchanged, root) = self.restore_publish(id, n, if_version, declaration).await?;
        match self
            .propose_with(ctx, id, p, session_id, None, Some((n, &unchanged, root)))
            .await?
        {
            Made::Published(a, v, _) => Ok(Proposed::Published(a, v)),
            Made::Checking(c, checks) => self.hand_over(ctx, c, checks).await,
        }
    }

    /// [`Store::propose_version_async`] for ClaxBot's `draft.publish`,
    /// journaled as `entry`; `guard` runs in the transaction that
    /// publishes it or proposes it.
    ///
    /// - The journal holds `entry`'s place: its answer, nothing proposed
    ///   ([`BotProposed::Journaled`]).
    /// - A candidate was proposed at `entry`'s place before (an earlier
    ///   attempt of the step): still checking, [`BotProposed::Checking`];
    ///   published, its answer `{version}` journaled now; refused, its
    ///   refusal ([`refusal_error`]), for the caller to journal as the
    ///   call's failure. Nothing is proposed again.
    /// - Nothing to check: published and journaled `{version}` in the
    ///   version's own transaction, as [`Store::publish_version_journaled`]
    ///   (exactly it, with no check registered).
    /// - Checks due: a candidate whose `call_json` names `entry`'s place
    ///   (`seq`, `attempt`, `op`, `args_hash`), [`BotProposed::Checking`],
    ///   handed to the runner. Its settling journals the call's answer at
    ///   that place and makes the run due ([`Store::settle_candidate_async`]).
    ///   With no runner installed it is settled before this returns.
    ///
    /// # Errors
    /// [`Store::propose_version_async`]'s; `key_reused`; a refused
    /// candidate's refusal.
    pub async fn propose_version_journaled(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        entry: &crate::bot_runs::CallEntry,
        guard: crate::bot_runs::Guard<'_>,
    ) -> Result<BotProposed> {
        if let Some(prev) = self.journaled(entry)? {
            return Ok(BotProposed::Journaled(prev));
        }
        if let Some(cand) = self.candidate_at_call(entry)? {
            return match cand.state {
                CandidateState::Checking => Ok(BotProposed::Checking(Box::new(cand))),
                CandidateState::Published => {
                    let n = cand.version_n.unwrap_or(cand.base + 1);
                    self.with_tx(|tx| self.journal_in(tx, entry, json!({"version": n})))
                        .map(BotProposed::Journaled)
                }
                CandidateState::Refused => Err(refusal_error(&cand)),
            };
        }
        if self.registered_checks().is_empty() {
            return self
                .publish_version_journaled(ctx, id, p, session_id, entry, guard)
                .await
                .map(BotProposed::Journaled);
        }
        let bot = BotCall { entry, guard };
        match self
            .propose_with(ctx, id, p, session_id, Some(bot), None)
            .await?
        {
            Made::Published(_, _, Some(j)) => Ok(BotProposed::Journaled(j)),
            Made::Published(_, _, None) => Err(CoreError::invalid(
                "internal",
                "a journaled publish was recorded without its journal entry",
            )),
            Made::Checking(c, _) => {
                if let Some(runner) = self.candidate_runner() {
                    runner(id, &c.id);
                    return Ok(BotProposed::Checking(Box::new(c)));
                }
                let failure = |c: &Candidate| plain_failure(c);
                let cid = c.id.clone();
                self.settle_candidate_async(ctx, &cid, &|_| {}, &failure)
                    .await?;
                match self.journaled(entry)? {
                    Some(j) => Ok(BotProposed::Journaled(j)),
                    None => {
                        let cand = self.candidate(&cid)?.ok_or(CoreError::NotFound)?;
                        Err(refusal_error(&cand))
                    }
                }
            }
        }
    }

    /// A candidate just proposed, handed to the runner; or, with none
    /// installed, settled now: its version, or its refusal.
    async fn hand_over(
        &self,
        ctx: &AuditCtx,
        cand: Candidate,
        checks: Vec<Check>,
    ) -> Result<Proposed> {
        let aid = ArtifactId::parse(&cand.artifact_id)?;
        if let Some(runner) = self.candidate_runner() {
            runner(&aid, &cand.id);
            return Ok(Proposed::Checking(cand, checks));
        }
        match self
            .settle_candidate_async(ctx, &cand.id, &|_| {}, &plain_failure)
            .await?
        {
            Settled::Published(made) => Ok(Proposed::Published(Box::new(made.1), made.2)),
            Settled::Refused(c) | Settled::Already(c) => match c.version_n {
                Some(n) => {
                    let a = self.get_artifact(&aid)?.ok_or(CoreError::NotFound)?;
                    let v = self.get_version(&aid, n)?.ok_or(CoreError::NotFound)?;
                    Ok(Proposed::Published(Box::new(a), v))
                }
                None => Err(refusal_error(&c)),
            },
        }
    }

    /// The proposal of [`Store::propose_version_async`],
    /// [`Store::propose_version_journaled`] and [`Store::propose_restore_async`]
    /// with checks registered. A restore (`restore`: the version restored
    /// and the paths whose bytes equal the current version's) puts every
    /// file of the new version, so it carries nothing, and its paths are
    /// history, not checked as a publish's; with nothing due it is recorded
    /// as [`VersionStep::Restore`] (its `root`, the third, the restored
    /// version's root contract). The proposal is given its root contract
    /// first ([`Store::contract_of_step`]): refused as the version would
    /// be, and its candidate keeps the `clax.json` the version would be
    /// written with, so its checks see, and it publishes, those files.
    async fn propose_with(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        bot: Option<BotCall<'_>>,
        restore: Option<(u32, &[String], Option<clax_core::contract::Version>)>,
    ) -> Result<Made> {
        // Refused as `record_version_locked` refuses it first, before its
        // root contract is decided: a declaration may not read or share
        // with its own artifact.
        if let Some(caps) = &p.capabilities {
            clax_core::db::ReadDecl::from_capabilities(caps, id.as_str())?;
        }
        let current = self.get_artifact(id)?.ok_or(CoreError::NotFound)?;
        if restore.is_none() {
            for path in put_paths(&p) {
                clax_core::publish::check_path_for(path, current.legacy_paths)?;
            }
        }
        let Some(expected) = p.if_version else {
            return Err(CoreError::invalid(
                "if_version_required",
                "if_version is required when updating an artifact",
            ));
        };
        if expected != current.current_version {
            return Err(CoreError::Conflict {
                current: current.current_version,
            });
        }
        let prev = match restore {
            Some(_) => BTreeMap::new(),
            None => self
                .get_version(id, expected)?
                .map(|v| v.files)
                .unwrap_or_default(),
        };
        check_collisions(
            carried_of(&prev, &p, false)
                .into_iter()
                .chain(put_paths(&p)),
        )?;
        let _lock = self.lock_content(id).await?;
        if expected > 0 && self.current_version_of(id)? == Some(expected) {
            self.clear_stray_locked(id, expected + 1, None).await?;
        }
        if expected > 0 {
            match self
                .record_pushes_locked(&AuditCtx::DAEMON, id, &super::pushes::Pusher::default())
                .await
            {
                Ok(r) => {
                    if let Some(commit) = r.blocked
                        && self.current_version_of(id)? == Some(expected)
                    {
                        return Err(super::pushes::push_refused(&commit));
                    }
                }
                Err(e) => {
                    tracing::warn!(artifact = id.as_str(), error = %e, "could not record pushed commits")
                }
            }
        }
        if let Some(current) = self.current_version_of(id)?
            && current != expected
        {
            return Err(CoreError::Conflict { current });
        }
        let step = match restore {
            Some((from, unchanged, root)) => VersionStep::Restore {
                from,
                unchanged,
                root,
            },
            None => VersionStep::Write,
        };
        let p = match self
            .contract_of_step(id, expected, &p, &prev, step)
            .await?
            .publish
        {
            Some(rooted) => rooted,
            None => p,
        };
        let carried: Vec<String> = carried_of(&prev, &p, false).into_iter().cloned().collect();
        let files = self
            .proposed_files(id, expected, &p, &prev, &carried)
            .await?;
        let person = self.proposer(ctx, &p, session_id)?;
        let reader = PublishRead {
            content: &*self.content,
            id,
            base: expected,
            p: &p,
            carried: &carried,
        };
        let proposal = Proposal {
            artifact: id,
            base: expected,
            files: &files,
            carried: &carried,
            person: person.as_deref(),
            reader: &reader,
        };
        let mut due: Vec<NewCheck> = Vec::new();
        for check in self.registered_checks() {
            for Due { what, detail } in check.due(&proposal).await? {
                due.push(NewCheck {
                    name: clax_core::checks::name(check.registrant(), &what),
                    detail,
                });
            }
        }
        if due.is_empty() {
            let (a, v, j) = self
                .record_version_locked(ctx, id, expected, &p, &prev, session_id, step, |tx, n| {
                    self.record_key_in(tx, &p, id, n)?;
                    let Some(bot) = &bot else {
                        return Ok(None);
                    };
                    (bot.guard)(&crate::bot_runs::Tx(tx))?;
                    self.journal_in(tx, bot.entry, json!({"version": n}))
                        .map(Some)
                })
                .await?;
            return Ok(Made::Published(Box::new(a), v, j));
        }
        let cid = clax_core::new_ulid();
        let put: Vec<NewFile<'_>> = p
            .files
            .iter()
            .filter_map(|(path, change)| match change {
                FileChange::Put(f) => Some(NewFile {
                    path,
                    bytes: &f.bytes,
                    content_type: &f.content_type,
                }),
                FileChange::Remove => None,
            })
            .collect();
        let write = VersionWrite {
            carry: carried.iter().map(String::as_str).collect(),
            put,
            meta: self.version_meta(&p, session_id)?,
        };
        self.content
            .write_branch(id, &cid, expected, &write)
            .await?;
        let new = NewCandidate {
            id: cid.clone(),
            artifact: id.clone(),
            base: expected,
            publish: Declared {
                restored_from: restore.map(|(from, ..)| from),
                ..Declared::of(&p)
            }
            .to_value(),
            files,
            carried,
            person,
            session_id: session_id.map(str::to_string),
            bot: bot.map(|b| (b.entry.run_id().to_string(), b.entry.step_n())),
            call: bot.map(|b| call_place(b.entry)),
            checks: due,
        };
        let unguarded = |_: &crate::bot_runs::Tx<'_>| Ok(());
        let guard: crate::bot_runs::Guard<'_> = match &bot {
            Some(b) => b.guard,
            None => &unguarded,
        };
        match self.propose_candidate_guarded(ctx, new, guard) {
            Ok((c, checks)) => Ok(Made::Checking(c, checks)),
            Err(e) => {
                if let Err(d) = self.content.drop_branch(id, &cid).await {
                    tracing::warn!(artifact = id.as_str(), candidate = cid, error = %d, "could not drop an unrecorded candidate's branch");
                }
                Err(e)
            }
        }
    }

    /// Every file of the version `p` would make over version `base` of
    /// `id` (whose files are `prev`, `carried` of them carried), with its
    /// hash: a carried file written before file hashes is hashed from its
    /// stored bytes.
    async fn proposed_files(
        &self,
        id: &ArtifactId,
        base: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        carried: &[String],
    ) -> Result<BTreeMap<String, FileMeta>> {
        let mut files = BTreeMap::new();
        for path in carried {
            let mut meta = prev[path].clone();
            if meta.sha256.is_none() {
                let bytes = self
                    .content
                    .read_file(id, base, path)
                    .await?
                    .ok_or_else(|| clax_core::content::missing(id, base, path))?;
                meta.sha256 = Some(sha256_hex(&bytes));
            }
            files.insert(path.clone(), meta);
        }
        for (path, change) in &p.files {
            if let FileChange::Put(f) = change {
                files.insert(
                    path.clone(),
                    FileMeta {
                        content_type: f.content_type.clone(),
                        size: f.bytes.len() as u64,
                        sha256: Some(sha256_hex(&f.bytes)),
                    },
                );
            }
        }
        Ok(files)
    }

    /// The person a proposal is for (a person key): `p`'s publisher, else
    /// its session's person, else whom `ctx` acts for.
    fn proposer(
        &self,
        ctx: &AuditCtx,
        p: &ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<Option<String>> {
        Ok(match &p.person {
            Some(person) => Some(person.clone()),
            None => match session_id {
                Some(sid) => self.get_session(sid)?.and_then(|s| s.person),
                None => None,
            },
        }
        .or_else(|| super::roles::actor_person(&ctx.actor)))
    }

    /// Settles the candidate `id` (see the [module docs](self)): runs each
    /// of its checks not decided against its branch, recording each
    /// decision; then, under the artifact's content lock, makes it the
    /// next version (written from its branch's files as a publish is,
    /// `version.publish` naming it) while its base is the current
    /// version; else refuses it: `conflict` when the base moved,
    /// `check_failed` or `check_inconclusive` with the names of the checks
    /// that refused it, `credits_exhausted` when its proposer has no
    /// credits left for the next check, and for any other error its code.
    /// Checks already decided run nothing again, so a candidate a process
    /// left checking settles when this is called again. A candidate
    /// settled already is answered as it is.
    ///
    /// `on_check` is called with the candidate after each check starts and
    /// after each is decided. A candidate a ClaxBot call proposed has that
    /// call answered at its place in the transaction that settles it
    /// (`{version}` in the version's; `failure`'s wording of the refusal
    /// in the refusal's), and its run made due; a call the run loop
    /// answered first (a wait it refused) refuses the candidate
    /// `call_answered`, so nothing is published that its script was told
    /// was not.
    ///
    /// # Errors
    /// The store's, when not even the refusal can be recorded.
    pub async fn settle_candidate_async(
        &self,
        ctx: &AuditCtx,
        id: &str,
        on_check: &(dyn Fn(&Candidate) + Send + Sync),
        failure: &CallFailure,
    ) -> Result<Settled> {
        let cand = self.candidate(id)?.ok_or(CoreError::NotFound)?;
        match cand.state {
            CandidateState::Refused => return Ok(Settled::Refused(cand)),
            CandidateState::Published => return Ok(Settled::Already(cand)),
            CandidateState::Checking => {}
        }
        let aid = ArtifactId::parse(&cand.artifact_id)?;
        let refuse = |e: &CoreError| -> Result<Candidate> {
            let (reason, detail, current) = refusal_of(e);
            self.refuse_candidate_answering(ctx, id, &reason, Some(&detail), current, Some(failure))
        };
        if let Err(e) = self.run_candidate_checks(ctx, &aid, &cand, on_check).await {
            return Ok(Settled::Refused(refuse(&e)?));
        }
        match self.accept_candidate(ctx, &aid, &cand).await {
            Ok((a, v)) => {
                if let Err(e) = self.content.drop_branch(&aid, id).await {
                    tracing::warn!(artifact = aid.as_str(), candidate = id, error = %e, "could not drop a published candidate's branch");
                }
                let cand = self.candidate(id)?.ok_or(CoreError::NotFound)?;
                Ok(Settled::Published(Box::new((cand, a, v))))
            }
            Err(e) => {
                let refused = refuse(&e)?;
                Ok(match refused.state {
                    CandidateState::Published => Settled::Already(refused),
                    _ => Settled::Refused(refused),
                })
            }
        }
    }

    /// Runs each of `cand`'s checks not decided, in the order they were
    /// made, recording each decision; the first that does not pass ends
    /// it, refusing the candidate.
    ///
    /// # Errors
    /// What refuses the candidate before its acceptance is tried:
    /// `check_failed`, `check_inconclusive`, `check_unavailable`,
    /// `credits_exhausted`, `conflict`, the proposer's lost right, a
    /// check's own error, the content store's and the store's.
    async fn run_candidate_checks(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
        on_check: &(dyn Fn(&Candidate) + Send + Sync),
    ) -> Result<()> {
        let checks = self.candidate_checks(&cand.id)?;
        if let Some(refused) = checks.iter().find(|c| c.state.refuses()) {
            return Err(check_refusal(refused.state, &refused.name));
        }
        let open: Vec<Check> = checks.into_iter().filter(|c| !c.state.decided()).collect();
        if open.is_empty() {
            return Ok(());
        }
        let registered = self.registered_checks();
        let reader = BranchRead {
            content: &*self.content,
            id: aid,
            branch: &cand.id,
        };
        let proposal = Proposal {
            artifact: aid,
            base: cand.base,
            files: &cand.files,
            carried: &cand.carried,
            person: cand.person.as_deref(),
            reader: &reader,
        };
        let started = chrono::DateTime::parse_from_rfc3339(&cand.created_at)
            .map(|t| t.with_timezone(&chrono::Utc))
            .map_err(|_| CoreError::Corrupt {
                artifact_id: cand.artifact_id.clone(),
                column: "created_at",
                version: None,
            })?;
        for c in open {
            let (registrant, what) = c.parts();
            let Some(check) = registered.iter().find(|k| k.registrant() == registrant) else {
                return Err(CoreError::invalid(
                    REASON_CHECK_UNAVAILABLE,
                    format!(
                        "no check named {registrant} is registered to run {}",
                        c.name
                    ),
                ));
            };
            // Nothing more is run, nor charged, once it could not be
            // published: its base no longer current, its run cancelled,
            // its proposer's right gone, its proposer out of credits.
            let current = self.current_version_of(aid)?.ok_or(CoreError::NotFound)?;
            if current != cand.base {
                return Err(CoreError::Conflict { current });
            }
            self.with_read(|db| may_still_publish_in(self, db, aid, cand))?;
            self.admit_check(cand)?;
            self.run_check(&c.id)?;
            on_check(cand);
            let decided = check.run(&proposal, what, &c.detail, started).await?;
            let state = CheckState::of(decided.outcome);
            self.decide_charged(ctx, cand, &c.id, decided)?;
            on_check(cand);
            if state.refuses() {
                return Err(check_refusal(state, &c.name));
            }
        }
        Ok(())
    }

    /// Refuses `credits_exhausted` when the person `cand` is for has no
    /// credits left this week (none is asked of a candidate no person
    /// proposed).
    fn admit_check(&self, cand: &Candidate) -> Result<()> {
        let Some(person) = self.payer_of(cand)? else {
            return Ok(());
        };
        let ov = self.bot_overrides();
        let usage =
            self.with_read(|c| crate::credits::week_usage_in(c, &ov, &person, self.now_utc()))?;
        if usage.weekly_milli - usage.spent_milli <= 0 {
            return Err(CoreError::invalid(
                REASON_CREDITS,
                "whoever proposed it has no credits left this week for its checks, so it is not published",
            ));
        }
        Ok(())
    }

    /// Whom `cand`'s checks are charged to: its ClaxBot run's person, else
    /// its proposer.
    fn payer_of(&self, cand: &Candidate) -> Result<Option<String>> {
        if let Some(run) = &cand.bot_run {
            return Ok(self
                .with_read(|c| crate::bot_runs::run_in(c, run))?
                .map(|r| r.person));
        }
        Ok(cand.person.clone())
    }

    /// Decides check `id` of `cand` as `decided`, its cost charged to the
    /// person `cand` is for (on its ClaxBot run's step, for a run's
    /// candidate) in the same transaction.
    fn decide_charged(
        &self,
        ctx: &AuditCtx,
        cand: &Candidate,
        id: &str,
        decided: Decided,
    ) -> Result<Check> {
        let person = self.payer_of(cand)?;
        let run = cand.bot_run.clone().zip(cand.bot_step);
        let ov = self.bot_overrides();
        let at = self.now_utc();
        self.with_tx(|tx| {
            let mut cost = CheckCost {
                lines: decided.cost.clone(),
                ..CheckCost::default()
            };
            if let Some(person) = &person
                && !decided.cost.is_empty()
            {
                let items: Vec<crate::credits::Metered> = decided
                    .cost
                    .iter()
                    .map(|c| {
                        crate::credits::Metered::new(
                            c.line.clone(),
                            c.qty,
                            crate::credits::KeySource::Instance,
                        )
                    })
                    .collect();
                let rows = crate::credits::charge_in(
                    tx,
                    &ov,
                    person,
                    run.as_ref().map(|(r, s)| (r.as_str(), *s)),
                    &items,
                    at,
                )?;
                cost.credits_milli = rows.iter().map(|r| r.credits_milli).sum();
                cost.charged = Some(person.clone());
                cost.run = run.as_ref().map(|(r, _)| r.clone());
            }
            let result = CheckResult {
                state: CheckState::of(decided.outcome),
                detail: decided.detail.clone(),
                cost,
            };
            self.decide_check_in(tx, ctx, id, &result, &self.now())
        })
    }

    /// Makes `cand` the next version of `aid` from its branch.
    async fn accept_candidate(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
    ) -> Result<(Artifact, Version)> {
        let current = self.get_artifact(aid)?.ok_or(CoreError::NotFound)?;
        if current.current_version != cand.base {
            return Err(CoreError::Conflict {
                current: current.current_version,
            });
        }
        if self.with_read(|c| call_answered_in(c, cand))? {
            return Err(call_answered());
        }
        self.with_read(|c| may_still_publish_in(self, c, aid, cand))?;
        let prev = self
            .get_version(aid, cand.base)?
            .map(|v| v.files)
            .unwrap_or_default();
        let mut files: BTreeMap<String, FileChange> = BTreeMap::new();
        for (path, meta) in &cand.files {
            if cand.carried.contains(path) {
                continue;
            }
            let bytes = self
                .content
                .read_branch_file(aid, &cand.id, path)
                .await?
                .ok_or_else(|| clax_core::content::missing_branch(aid, &cand.id))?;
            if bytes.len() as u64 != meta.size
                || meta.sha256.as_deref() != Some(&sha256_hex(&bytes))
            {
                return Err(candidate_changed(&cand.id, path));
            }
            files.insert(
                path.clone(),
                FileChange::Put(DecodedFile {
                    bytes,
                    content_type: meta.content_type.clone(),
                }),
            );
        }
        for path in prev.keys() {
            if !cand.files.contains_key(path) {
                files.insert(path.clone(), FileChange::Remove);
            }
        }
        let declared: Declared =
            serde_json::from_value(cand.publish.clone()).map_err(|_| CoreError::Corrupt {
                artifact_id: cand.artifact_id.clone(),
                column: "publish_json",
                version: None,
            })?;
        let restored = declared.restored_from.is_some();
        let p = declared.into_publish(files, cand.base);
        let (a, v, ()) = self
            .write_version_step_async(
                ctx,
                aid,
                cand.base,
                &p,
                &prev,
                cand.session_id.as_deref(),
                VersionStep::Candidate {
                    id: &cand.id,
                    restored,
                },
                |tx, n| {
                    may_still_publish_in(self, tx, aid, cand)?;
                    self.record_key_in(tx, &p, aid, n)?;
                    if cand.bot_run.is_some() {
                        if call_answered_in(tx, cand)? {
                            return Err(call_answered());
                        }
                        answer_call_in(tx, cand, true, json!({"version": n}), &self.now())?;
                    }
                    Ok(())
                },
            )
            .await?;
        Ok((a, v))
    }
}

/// The refusal of a candidate whose check `name` decided `state`.
fn check_refusal(state: CheckState, name: &str) -> CoreError {
    let (code, said) = match state {
        CheckState::Inconclusive => (REASON_CHECK_INCONCLUSIVE, "could not decide"),
        _ => (REASON_CHECK_FAILED, "failed"),
    };
    CoreError::invalid(
        code,
        format!("its check {name} {said}, so it is not published"),
    )
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
