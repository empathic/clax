//! Proposed versions and their checks (`candidates`, `checks`, migration
//! 77; docs/superpowers/specs/2026-12-03-proposed-versions-design.md).
//!
//! - **A candidate** is a version proposed on a base version, kept while
//!   its packs' cases run: its files' record (every file as a version's
//!   `files_json`, and the paths carried unchanged from the base), the
//!   publish's declared fields (`publish_json`), who proposed it and who
//!   pays. Its files are a branch of the artifact's content, which the
//!   caller writes before proposing it. Its state is `checking`, then
//!   `published` (the version's own transaction marks it,
//!   [`publish_candidate_in`]) or `refused` ([`Store::refuse_candidate`]),
//!   and it never leaves either.
//! - **A check** is one named part of a candidate's checks, or of a
//!   version's re-test on a new build: `running`, then `passed`, `failed`,
//!   `inconclusive` or `skipped` ([`Store::decide_check`]), with the
//!   cases it counted, the failing cases' names and codes, and what it
//!   cost and whom it charged.
//! - **Recorded.** Each change writes its event in its own transaction:
//!   `version.propose` and each check's `check.start` with the candidate,
//!   `check.result` with a decision, `version.refuse` with a refusal (and
//!   `check.result`, `skipped`, for each check still running then). The
//!   bodies carry IDs, hashes, names, counts and outcomes, never file
//!   contents or document values: a refusal's detail (a failing case's
//!   expected and got values) is kept on the row alone.
//! - **Kept.** Rows are kept as events are; a refused candidate's detail
//!   is dropped with its branch ([`Store::drop_refused_candidates`]).

use super::Store;
use clax_core::ArtifactId;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord, content_manifest_sha256};
use clax_core::content::ContentStore;
use clax_core::model::FileMeta;
use clax_core::packs::{CasesOutcome, CasesRun, Payer, TreeRead, VersionTree};
use clax_core::publish::{DecodedFile, FileChange, ValidatedPublish};
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The code of a candidate whose base is no longer the current version
/// when it would be accepted.
pub const REASON_CONFLICT: &str = "conflict";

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
    Running,
    Passed,
    Failed,
    Inconclusive,
    /// Not run, refusing nothing: a carried pack's re-run that whoever
    /// answers for the clax could not be charged for, or a check still
    /// running when its candidate was refused for another reason.
    Skipped,
}

impl CheckState {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CheckState::Running => "running",
            CheckState::Passed => "passed",
            CheckState::Failed => "failed",
            CheckState::Inconclusive => "inconclusive",
            CheckState::Skipped => "skipped",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<CheckState> {
        Ok(match s {
            "running" => CheckState::Running,
            "passed" => CheckState::Passed,
            "failed" => CheckState::Failed,
            "inconclusive" => CheckState::Inconclusive,
            "skipped" => CheckState::Skipped,
            other => return Err(bad_text("a check state", other)),
        })
    }

    /// Whether it refuses the candidate it is on.
    #[must_use]
    pub fn refuses(self) -> bool {
        matches!(self, CheckState::Failed | CheckState::Inconclusive)
    }
}

fn bad_text(what: &str, s: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("{what} {s:?}").into(),
    )
}

/// A case that did not pass, as a check names it: its name and the code
/// of its outcome (`failed`, `inconclusive`, or the error code it threw).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Failing {
    pub name: String,
    pub code: String,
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
    /// The refusal's detail (`{packs: […]}` for its cases, `{current}`
    /// for a conflict), until its branch is dropped.
    pub detail: Option<Value>,
    /// The publish's declared fields, without file bytes.
    pub publish: Value,
    pub files: BTreeMap<String, FileMeta>,
    /// The paths carried unchanged from the base.
    pub carried: Vec<String>,
    pub content_sha256: Option<String>,
    /// Who proposed it (a person key), when a person or their agent did.
    pub person: Option<String>,
    pub session_id: Option<String>,
    /// The ClaxBot run (and its step) whose `draft.publish` proposed it.
    pub bot_run: Option<String>,
    pub bot_step: Option<i64>,
    /// Where the proposing call waits for its outcome (a ClaxBot call's
    /// place), as its caller gave it.
    pub call: Option<Value>,
    /// Who pays for its checks (a person key), and the run charged.
    pub payer: Option<String>,
    pub payer_run: Option<String>,
    pub payer_step: Option<i64>,
    /// The pushed commit it is, when a push proposed it: reserved, as no
    /// push proposes a candidate (pushed commits are made versions with
    /// their packs checked inline), so always `None` for now.
    pub commit: Option<String>,
    pub created_at: String,
    pub settled_at: Option<String>,
    /// When its branch and detail were dropped (a refused candidate past
    /// its keeping).
    pub files_dropped_at: Option<String>,
}

impl Candidate {
    /// Who pays for its checks.
    #[must_use]
    pub fn payer(&self) -> Option<Payer> {
        let person = self.payer.clone()?;
        Some(match (&self.payer_run, self.payer_step) {
            (Some(run), Some(step)) => Payer::Run {
                person,
                run: run.clone(),
                step,
            },
            _ => Payer::Person(person),
        })
    }
}

/// A check as the store keeps it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub id: String,
    pub artifact_id: String,
    /// The candidate it is on, or else the version (`version_n`).
    pub candidate_id: Option<String>,
    pub version_n: Option<u32>,
    pub name: String,
    pub pack: Option<String>,
    pub hash: Option<String>,
    pub build: String,
    pub state: CheckState,
    pub passed: Option<u32>,
    pub total: Option<u32>,
    pub failing: Vec<Failing>,
    /// The compute its cases used (MiB·ms) and the credits it was charged.
    pub compute: Option<i64>,
    pub credits_milli: Option<i64>,
    /// Whom it charged (a person key), and the run.
    pub charged: Option<String>,
    pub charged_run: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// A check to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCheck {
    pub name: String,
    pub pack: Option<String>,
    pub hash: Option<String>,
    pub build: String,
}

impl NewCheck {
    /// The check of `pack`'s cases at `hash` on `build`: `cases:<pack>`.
    #[must_use]
    pub fn cases(pack: &str, hash: &str, build: &str) -> NewCheck {
        NewCheck {
            name: format!("cases:{pack}"),
            pack: Some(pack.to_string()),
            hash: Some(hash.to_string()),
            build: build.to_string(),
        }
    }
}

/// A check's decision.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckResult {
    pub state: CheckState,
    pub passed: Option<u32>,
    pub total: Option<u32>,
    pub failing: Vec<Failing>,
    pub compute: Option<i64>,
    pub credits_milli: Option<i64>,
    /// Who was charged.
    pub charged: Option<Payer>,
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
    pub payer: Option<Payer>,
    /// Reserved for a pushed commit proposed ([`Candidate::commit`]).
    pub commit: Option<String>,
    /// Its checks, started with it.
    pub checks: Vec<NewCheck>,
}

const SELECT_CANDIDATE: &str =
    "SELECT id, artifact_id, base, state, version_n, reason, detail_json,
    publish_json, files_json, carried_json, content_sha256, person, session_id, bot_run,
    bot_step, call_json, payer, payer_run, payer_step, commit_id, created_at, settled_at,
    files_dropped_at FROM candidates";

const SELECT_CHECK: &str = "SELECT id, artifact_id, candidate_id, version_n, name, pack, hash,
    build, state, passed, total, failing_json, compute, credits_milli, charged, charged_run,
    started_at, ended_at FROM checks";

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
        payer: r.get(16)?,
        payer_run: r.get(17)?,
        payer_step: r.get(18)?,
        commit: r.get(19)?,
        created_at: r.get(20)?,
        settled_at: r.get(21)?,
        files_dropped_at: r.get(22)?,
    })
}

fn row_to_check(r: &Row<'_>) -> rusqlite::Result<Check> {
    Ok(Check {
        id: r.get(0)?,
        artifact_id: r.get(1)?,
        candidate_id: r.get(2)?,
        version_n: r.get(3)?,
        name: r.get(4)?,
        pack: r.get(5)?,
        hash: r.get(6)?,
        build: r.get(7)?,
        state: CheckState::parse(&r.get::<_, String>(8)?)?,
        passed: r.get(9)?,
        total: r.get(10)?,
        failing: opt_json_col(r, 11)?.unwrap_or_default(),
        compute: r.get(12)?,
        credits_milli: r.get(13)?,
        charged: r.get(14)?,
        charged_run: r.get(15)?,
        started_at: r.get(16)?,
        ended_at: r.get(17)?,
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

/// The `files` member of a version or candidate record: each file's
/// `sha256:` hash, size and type.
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

/// The subject of a check's record: its candidate, or its version.
fn subject(rec: AuditRecord, check: &Check) -> AuditRecord {
    let rec = rec.with("check", check.id.as_str());
    match (&check.candidate_id, check.version_n) {
        (Some(c), _) => rec.with("candidate", c.as_str()),
        (None, n) => rec.with("n", n),
    }
}

impl Store {
    /// Proposes `new` (see the [module docs](self)): its row,
    /// `version.propose`, and each of its checks started with
    /// `check.start`, in one transaction.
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
            let (payer, payer_run, payer_step) = match &new.payer {
                Some(Payer::Person(p)) => (Some(p.clone()), None, None),
                Some(Payer::Run { person, run, step }) => {
                    (Some(person.clone()), Some(run.clone()), Some(*step))
                }
                None => (None, None, None),
            };
            tx.execute(
                "INSERT INTO candidates (id, artifact_id, base, state, publish_json, files_json,
                    carried_json, content_sha256, person, session_id, bot_run, bot_step,
                    call_json, payer, payer_run, payer_step, commit_id, created_at, seq)
                 VALUES (?1, ?2, ?3, 'checking', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16, ?17, (SELECT COALESCE(MAX(seq), 0) + 1 FROM candidates))",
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
                    payer,
                    payer_run,
                    payer_step,
                    new.commit,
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
            if let Some(c) = &new.commit {
                rec = rec.with("commit", c.as_str());
            }
            rec.ids.artifact = Some(new.artifact.as_str().to_string());
            self.record_audit(tx, ctx, rec)?;
            let mut checks = Vec::with_capacity(new.checks.len());
            for c in &new.checks {
                checks.push(self.start_check_in(
                    tx,
                    ctx,
                    &new.artifact,
                    Some(&new.id),
                    None,
                    c,
                    &now,
                )?);
            }
            let cand = candidate_in(tx, &new.id)?.ok_or(CoreError::NotFound)?;
            Ok((cand, checks))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start_check_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        ctx: &AuditCtx,
        artifact: &ArtifactId,
        candidate: Option<&str>,
        version: Option<u32>,
        new: &NewCheck,
        now: &str,
    ) -> Result<Check> {
        let id = clax_core::new_ulid();
        tx.execute(
            "INSERT INTO checks (id, artifact_id, candidate_id, version_n, name, pack, hash,
                build, state, started_at, seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'running', ?9,
                (SELECT COALESCE(MAX(seq), 0) + 1 FROM checks))",
            params![
                id,
                artifact.as_str(),
                candidate,
                version,
                new.name,
                new.pack,
                new.hash,
                new.build,
                now
            ],
        )?;
        let check = check_in(tx, &id)?.ok_or(CoreError::NotFound)?;
        let mut rec = subject(AuditRecord::new(AuditKind::CheckStart, now), &check)
            .with("name", new.name.as_str())
            .with("pack", new.pack.clone())
            .with("hash", new.hash.clone())
            .with("build", new.build.as_str());
        rec.ids.artifact = Some(artifact.as_str().to_string());
        self.record_audit(tx, ctx, rec)?;
        Ok(check)
    }

    /// Starts `new` on version `n` of `id` (its re-test on a new build),
    /// recording `check.start`.
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact or version; the
    /// store's.
    pub fn start_version_check(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        n: u32,
        new: &NewCheck,
    ) -> Result<Check> {
        self.with_tx(|tx| {
            tx.query_row(
                "SELECT 1 FROM versions v JOIN artifacts a ON a.id = v.artifact_id
                 WHERE v.artifact_id = ?1 AND v.n = ?2 AND a.deleted_at IS NULL",
                params![id.as_str(), n],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(CoreError::NotFound)?;
            let now = self.now();
            self.start_check_in(tx, ctx, id, None, Some(n), new, &now)
        })
    }

    /// Decides the running check `id` as `result`, recording
    /// `check.result`. A check decided already is answered as it is, and
    /// nothing is recorded.
    ///
    /// # Errors
    /// `NotFound` for an unknown check; `invalid_args` for a result whose
    /// state is `running`; the store's.
    pub fn decide_check(&self, ctx: &AuditCtx, id: &str, result: &CheckResult) -> Result<Check> {
        if result.state == CheckState::Running {
            return Err(CoreError::invalid(
                "invalid_args",
                "a check is decided with a state other than running",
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
        if check.state != CheckState::Running {
            return Ok(check);
        }
        let (charged, charged_run) = match &result.charged {
            Some(Payer::Person(p)) => (Some(p.clone()), None),
            Some(Payer::Run { person, run, .. }) => (Some(person.clone()), Some(run.clone())),
            None => (None, None),
        };
        tx.execute(
            "UPDATE checks SET state = ?2, passed = ?3, total = ?4, failing_json = ?5,
                compute = ?6, credits_milli = ?7, charged = ?8, charged_run = ?9, ended_at = ?10
             WHERE id = ?1",
            params![
                id,
                result.state.as_str(),
                result.passed,
                result.total,
                serde_json::to_string(&result.failing).expect("serialisable list"),
                result.compute,
                result.credits_milli,
                charged,
                charged_run,
                now
            ],
        )?;
        let mut rec = subject(AuditRecord::new(AuditKind::CheckResult, now), &check)
            .with("name", check.name.as_str())
            .with("pack", check.pack.clone())
            .with("hash", check.hash.clone())
            .with("build", check.build.as_str())
            .with("outcome", result.state.as_str())
            .with("passed", result.passed)
            .with("total", result.total)
            .with(
                "failing",
                serde_json::to_value(&result.failing).expect("serialisable list"),
            )
            .with("compute", result.compute)
            .with("credits_milli", result.credits_milli)
            .with("charged", charged)
            .with("charged_run", charged_run);
        rec.ids.artifact = Some(check.artifact_id.clone());
        self.record_audit(tx, ctx, rec)?;
        check_in(tx, id)?.ok_or(CoreError::NotFound)
    }

    /// Refuses the checking candidate `id` for `reason` (a refusal code)
    /// with `detail`, recording `check.result` (`skipped`) for each of its
    /// checks still running and `version.refuse` naming those that
    /// refused it; `current` is the version that was current, for a
    /// conflict. A candidate settled already is answered as it is, and
    /// nothing is recorded.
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
            let mut failed = Vec::new();
            for check in checks_of_in(tx, id)? {
                if check.state == CheckState::Running {
                    let skipped = CheckResult {
                        state: CheckState::Skipped,
                        passed: None,
                        total: None,
                        failing: Vec::new(),
                        compute: None,
                        credits_milli: None,
                        charged: None,
                    };
                    self.decide_check_in(tx, ctx, &check.id, &skipped, &now)?;
                } else if check.state.refuses() {
                    failed.push(check.name);
                }
            }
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
            if let Some(c) = &cand.commit {
                rec = rec.with("commit", c.as_str());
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
    /// `version.refuse` are attributed as a publish of the same files
    /// with no case to run would be. A candidate whose proposal is not in
    /// the journal reads as an unknown actor (`anonymous`), never as the
    /// owner or Clax.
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

    /// The checks of each of `ids`, in one query, in the order they
    /// started.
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
                if let Some(cid) = k.candidate_id.clone() {
                    out.entry(cid).or_default().push(k);
                }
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

    /// The checks of candidate `id`, in the order they started.
    ///
    /// # Errors
    /// The store's.
    pub fn candidate_checks(&self, id: &str) -> Result<Vec<Check>> {
        self.with_read(|c| checks_of_in(c, id))
    }

    /// The checks of version `n` of `id` (its re-tests on new builds), in
    /// the order they started.
    ///
    /// # Errors
    /// The store's.
    pub fn version_checks(&self, id: &ArtifactId, n: u32) -> Result<Vec<Check>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_CHECK} WHERE artifact_id = ?1 AND version_n = ?2 ORDER BY seq"
            ))?;
            let rows = stmt
                .query_map(params![id.as_str(), n], row_to_check)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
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
/// answered with: what a publish of the same files was refused with
/// before candidates (`conflict` with the current version; the version
/// check's refusal, `tests_failed` and `tests_inconclusive` among them,
/// with its detail; `credits_exhausted`; any other code with its message).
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
        "tests_failed" => clax_core::packs::CODE_TESTS_FAILED,
        "tests_inconclusive" => clax_core::packs::CODE_TESTS_INCONCLUSIVE,
        "invalid_pack" => clax_core::packs::CODE_INVALID_PACK,
        "packs_unavailable" => clax_core::packs::CODE_PACKS_UNAVAILABLE,
        "credits_exhausted" => "credits_exhausted",
        "push_refused" => "push_refused",
        "version_present" => "version_present",
        "repo_unavailable" => "repo_unavailable",
        REASON_CHANGED => REASON_CHANGED,
        REASON_WITHDRAWN => REASON_WITHDRAWN,
        "forbidden" => "forbidden",
        _ => "internal",
    };
    if detail.is_empty() {
        CoreError::invalid(code, message)
    } else {
        clax_core::packs::PackRefused {
            code,
            message,
            detail,
        }
        .into()
    }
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
pub type Runner = std::sync::Arc<dyn Fn(&ArtifactId, &str) + Send + Sync>;

/// What a proposal came to ([`Store::propose_version_async`]).
#[derive(Debug)]
pub enum Proposed {
    /// Nothing had to be checked: the version is made.
    Published(clax_core::model::Artifact, clax_core::model::Version),
    /// A candidate, checking, with its checks.
    Checking(Candidate, Vec<Check>),
}

/// What settling a candidate came to ([`Store::settle_candidate_async`]).
#[derive(Debug)]
pub enum Settled {
    /// Its checks passed and its base was current: the version it became.
    Published(
        Box<(
            Candidate,
            clax_core::model::Artifact,
            clax_core::model::Version,
        )>,
    ),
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
    pub run: Option<(String, i64)>,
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
            run: p.run.clone(),
        }
    }

    /// As JSON.
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("serialisable")
    }

    /// The publish of `files` on version `base` it declares, accepting
    /// candidate `candidate`.
    fn into_publish(
        self,
        files: BTreeMap<String, FileChange>,
        base: u32,
        candidate: &str,
    ) -> ValidatedPublish {
        ValidatedPublish {
            title: self.title,
            description: self.description,
            icon: self.icon,
            label: self.label,
            if_version: Some(base),
            capabilities: self.capabilities,
            files,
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
            manifest_rendered: false,
            run: self.run,
            candidate: Some(candidate.to_string()),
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
impl TreeRead for BranchRead<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.content
            .read_branch_file(self.id, self.branch, path)
            .await
    }
}

/// A check's decision from what its cases came to, charged to `charged`
/// unless running them cost nothing (a result kept before answered them).
fn decided(run: &CasesRun, charged: Option<Payer>) -> CheckResult {
    let charged = charged.filter(|_| run.compute > 0 || run.credits_milli > 0);
    CheckResult {
        state: match run.outcome {
            CasesOutcome::Passed => CheckState::Passed,
            CasesOutcome::Failed => CheckState::Failed,
            CasesOutcome::Inconclusive => CheckState::Inconclusive,
        },
        passed: Some(run.passed),
        total: Some(run.total),
        failing: run
            .failing
            .iter()
            .map(|(name, code)| Failing {
                name: name.clone(),
                code: code.clone(),
            })
            .collect(),
        compute: Some(run.compute),
        credits_milli: Some(run.credits_milli),
        charged,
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
/// committed before it is seen; the landed-write rule,
/// [`crate::landed`]: the right is decided at one point, before the
/// write). A ClaxBot run's candidate: its run has not been cancelled or
/// ended (else [`REASON_WITHDRAWN`]) and the person it acts for may still
/// write the artifact, as its `draft.publish` was guarded
/// ([`Store::check_bot_write_in`]). Any other: its proposer stands as a
/// pusher does at the moment its commit is recorded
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
        CoreError::PackRefused(r) => {
            let mut detail = r.detail.clone();
            detail.insert("message".into(), r.message.clone().into());
            (r.code.to_string(), Value::Object(detail), None)
        }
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

impl Store {
    /// Installs `runner`, which settles each candidate proposed here
    /// ([`Store::propose_version_async`]); with none installed, a version
    /// whose packs have cases to run is checked in one step. Replaces any
    /// earlier one.
    pub fn set_candidate_runner(&self, runner: Runner) {
        *self.candidate_runner.write().unwrap() = Some(runner);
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
    pub(super) fn candidate_runner(&self) -> Option<Runner> {
        self.candidate_runner.read().unwrap().clone()
    }

    /// Settles the candidate `id` (see the [module docs](self)): runs the
    /// cases of each of its checks still running against its branch,
    /// within the suite's budget from its proposal, recording each
    /// decision; then, under the artifact's content lock, makes it the
    /// next version (written from its branch's files as a publish is,
    /// the version's packs answered from the results its checks kept,
    /// `version.publish` naming it) while its base is the current
    /// version; else refuses it: `conflict` when the base moved, the
    /// version check's refusal (`tests_failed`, `tests_inconclusive`,
    /// `invalid_pack`, …) with its detail, `credits_exhausted` when who
    /// pays cannot, and for any other error its code. Results already kept
    /// run nothing again, so a candidate a process left checking settles
    /// when this is called again. A candidate settled already is answered
    /// as it is.
    ///
    /// `on_check` is called with the candidate after each check is
    /// decided. A candidate a ClaxBot call proposed has that call
    /// answered at its place in the transaction that settles it (`{version}`
    /// in the version's; `failure`'s wording of the refusal in the
    /// refusal's), and its run made due; a call the run loop answered
    /// first (a wait it refused) refuses the candidate `call_answered`,
    /// so nothing is published that its script was told was not.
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
        if let Err(e) = self.check_candidate(ctx, &aid, &cand, on_check).await {
            let (reason, detail, current) = refusal_of(&e);
            let refused = self.refuse_candidate_answering(
                ctx,
                id,
                &reason,
                Some(&detail),
                current,
                Some(failure),
            )?;
            return Ok(Settled::Refused(refused));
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
                let (reason, detail, current) = refusal_of(&e);
                let refused = self.refuse_candidate_answering(
                    ctx,
                    id,
                    &reason,
                    Some(&detail),
                    current,
                    Some(failure),
                )?;
                Ok(match refused.state {
                    CandidateState::Published => Settled::Already(refused),
                    _ => Settled::Refused(refused),
                })
            }
        }
    }

    /// The tree of `cand`'s files, read from its branch, listing `packs`.
    fn candidate_tree<'a>(
        &'a self,
        aid: &'a ArtifactId,
        cand: &'a Candidate,
        packs: &'a [String],
        reader: &'a BranchRead<'a>,
    ) -> VersionTree<'a> {
        VersionTree::new(aid, cand.base + 1, packs, &cand.files, reader).paid_by(cand.payer())
    }

    /// Runs `cand`'s checks still running ([`Store::run_candidate_checks`]);
    /// then, while none refuses it, checks again on this build each pack
    /// that is due on it ([`clax_core::packs::VersionCheck::due`]) and no
    /// check of `cand` decided on it: a build changed since its checks
    /// ran. Each such pack is a new check of `cand`, run as any check is
    /// (outside the content lock, charged once for its hash and build,
    /// within what is left of the suite's budget from its proposal), so
    /// its acceptance has a decision of its own for every pack it brings
    /// and runs no case.
    ///
    /// # Errors
    /// [`Store::run_candidate_checks`]'s; the version check's refusal.
    async fn check_candidate(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
        on_check: &(dyn Fn(&Candidate) + Send + Sync),
    ) -> Result<()> {
        loop {
            self.run_candidate_checks(ctx, aid, cand, on_check).await?;
            if !self.recheck_on_this_build(ctx, aid, cand).await? {
                return Ok(());
            }
        }
    }

    /// Starts a check of `cand` on this build for each pack due on it that
    /// no check of `cand` decided on it, unless one of its checks refuses
    /// it already: whether any was started.
    async fn recheck_on_this_build(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
    ) -> Result<bool> {
        let Some(check) = self.version_check() else {
            return Ok(false);
        };
        let checks = self.candidate_checks(&cand.id)?;
        if checks.iter().any(|c| c.state.refuses()) {
            return Ok(false);
        }
        let reader = BranchRead {
            content: &*self.content,
            id: aid,
            branch: &cand.id,
        };
        let manifest = reader
            .read(clax_core::manifest::MANIFEST_PATH)
            .await?
            .unwrap_or_default();
        let packs = clax_core::packs::listed(&manifest).unwrap_or_default();
        if packs.is_empty() {
            return Ok(false);
        }
        let tree = self.candidate_tree(aid, cand, &packs, &reader);
        let due = check.due(&tree).await?;
        let new: Vec<NewCheck> = due
            .packs
            .iter()
            .filter(|p| {
                !checks
                    .iter()
                    .any(|c| c.build == due.build && c.hash.as_deref() == Some(p.hash.as_str()))
            })
            .map(|p| NewCheck::cases(&p.name, &p.hash, &due.build))
            .collect();
        if new.is_empty() {
            return Ok(false);
        }
        self.with_tx(|tx| {
            let now = self.now();
            for n in &new {
                self.start_check_in(tx, ctx, aid, Some(&cand.id), None, n, &now)?;
            }
            Ok(())
        })?;
        Ok(true)
    }

    /// What `cand`'s checks decided on `build`, by pack hash: what its
    /// acceptance is answered from.
    ///
    /// # Errors
    /// The store's.
    fn checked_on(&self, cand: &Candidate, build: &str) -> Result<BTreeMap<String, CasesRun>> {
        Ok(self
            .candidate_checks(&cand.id)?
            .into_iter()
            .filter(|c| c.build == build)
            .filter_map(|c| {
                let outcome = match c.state {
                    CheckState::Passed => CasesOutcome::Passed,
                    CheckState::Failed => CasesOutcome::Failed,
                    CheckState::Inconclusive => CasesOutcome::Inconclusive,
                    CheckState::Running | CheckState::Skipped => return None,
                };
                Some((
                    c.hash?,
                    CasesRun {
                        outcome,
                        passed: c.passed.unwrap_or(0),
                        total: c.total.unwrap_or(0),
                        failing: c.failing.into_iter().map(|f| (f.name, f.code)).collect(),
                        compute: c.compute.unwrap_or(0),
                        credits_milli: c.credits_milli.unwrap_or(0),
                    },
                ))
            })
            .collect())
    }

    /// Runs the cases of each of `cand`'s checks still running, recording
    /// each decision.
    ///
    /// # Errors
    /// What refuses the candidate before its acceptance is tried:
    /// `packs_unavailable` with no check installed, `credits_exhausted`,
    /// the content store's and the store's.
    async fn run_candidate_checks(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
        on_check: &(dyn Fn(&Candidate) + Send + Sync),
    ) -> Result<()> {
        let running: Vec<Check> = self
            .candidate_checks(&cand.id)?
            .into_iter()
            .filter(|c| c.state == CheckState::Running)
            .collect();
        if running.is_empty() {
            return Ok(());
        }
        let check = self
            .version_check()
            .ok_or_else(clax_core::packs::packs_unavailable)?;
        let reader = BranchRead {
            content: &*self.content,
            id: aid,
            branch: &cand.id,
        };
        let manifest = reader
            .read(clax_core::manifest::MANIFEST_PATH)
            .await?
            .unwrap_or_default();
        let packs = clax_core::packs::listed(&manifest).unwrap_or_default();
        let tree = self.candidate_tree(aid, cand, &packs, &reader);
        let started = chrono::DateTime::parse_from_rfc3339(&cand.created_at)
            .map(|t| t.with_timezone(&chrono::Utc))
            .map_err(|_| CoreError::Corrupt {
                artifact_id: cand.artifact_id.clone(),
                column: "created_at",
                version: None,
            })?;
        for c in running {
            let Some(pack) = c.pack.as_deref() else {
                continue;
            };
            // Nothing more is run, nor charged, once it could not be
            // published: its base no longer current, its run cancelled,
            // its proposer's right gone.
            let current = self.current_version_of(aid)?.ok_or(CoreError::NotFound)?;
            if current != cand.base {
                return Err(CoreError::Conflict { current });
            }
            self.with_read(|db| may_still_publish_in(self, db, aid, cand))?;
            let run = check.run_cases(&tree, pack, started).await?;
            self.decide_check(ctx, &c.id, &decided(&run, cand.payer()))?;
            on_check(cand);
        }
        Ok(())
    }

    /// Makes `cand` the next version of `aid` from its branch.
    async fn accept_candidate(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        cand: &Candidate,
    ) -> Result<(clax_core::model::Artifact, clax_core::model::Version)> {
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
                || meta.sha256.as_deref() != Some(&clax_core::audit::sha256_hex(&bytes))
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
        let p = declared.into_publish(files, cand.base, &cand.id);
        let build = self
            .version_check()
            .and_then(|c| c.tests_build())
            .unwrap_or_default();
        let accepting = super::packs::Accepting {
            checked: self.checked_on(cand, &build)?,
            payer: cand.payer(),
        };
        let (a, v, ()) = self
            .write_version_step_async(
                ctx,
                aid,
                cand.base,
                &p,
                &prev,
                cand.session_id.as_deref(),
                super::artifacts::VersionStep::Candidate(&accepting),
                |tx, n| {
                    may_still_publish_in(self, tx, aid, cand)?;
                    self.record_key_in(tx, &p, aid, n)?;
                    if let Some(run) = &cand.bot_run {
                        if call_answered_in(tx, cand)? {
                            return Err(call_answered());
                        }
                        super::packs::published_by_run_in(tx, aid, n, run)?;
                        answer_call_in(tx, cand, true, json!({"version": n}), &self.now())?;
                    }
                    Ok(())
                },
            )
            .await?;
        Ok((a, v))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
