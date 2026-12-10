//! Packs' evals and their trials (`pack_evals` and `pack_eval_trials`,
//! migration 76; the Pack API reference, 7.7; the packs design, section 5,
//! "Cases: tests and evals").
//!
//! - **An eval** is of one pack of one clax, at the current version's
//!   hash when it started and the version that carried it (whose cases it runs), on a
//!   build; started by someone (`by`, as the store names an actor) for a
//!   person, who pays for its runs. It is `running` until each of its
//!   trials is judged (`ended`) or it is stopped (`cancelled`).
//! - **A trial** is one run of a case's agent at one tier: its place
//!   (case, tier, trial from 1), its number in the eval (`ordinal`, from 1,
//!   in the order made), the run that is it, and, once judged, its verdict,
//!   the report of what did not hold and the credits its run spent. A
//!   trial is judged once ([`Store::keep_trial`]).
//! - **Made together.** [`Store::create_eval`] makes the eval, every trial
//!   and every trial's run in one transaction: each run is queued with no
//!   artifact, started by `eval:<eval ID>`
//!   ([`crate::bot_runs::EVAL_STARTED_BY`]), so a crash leaves all of them
//!   or none, and nothing of an eval is made later from memory. The runs of
//!   a person's evals that have not ended are held, with the new ones, to
//!   the start's `max_live`.
//! - **Kept per pack.** Of an artifact's pack, the newest `keep` evals that
//!   are not running are kept, and any that is running; deleting the
//!   artifact removes its evals and their trials.

use super::Store;
use crate::bot_runs::{LIVE, NewEvalRun, Run};
use clax_core::audit::AuditCtx;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

/// The code of a start whose runs would take a person past their live
/// runs' bound.
pub use crate::bot_runs::CODE_TOO_MANY_RUNS;

/// An eval's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalStatus {
    Running,
    Ended,
    Cancelled,
}

impl EvalStatus {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            EvalStatus::Running => "running",
            EvalStatus::Ended => "ended",
            EvalStatus::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<EvalStatus> {
        Ok(match s {
            "running" => EvalStatus::Running,
            "ended" => EvalStatus::Ended,
            "cancelled" => EvalStatus::Cancelled,
            other => {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    format!("an eval status {other:?}").into(),
                ));
            }
        })
    }
}

/// A trial's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialVerdict {
    Passed,
    Failed,
    Inconclusive,
}

impl TrialVerdict {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            TrialVerdict::Passed => "passed",
            TrialVerdict::Failed => "failed",
            TrialVerdict::Inconclusive => "inconclusive",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<TrialVerdict> {
        Ok(match s {
            "passed" => TrialVerdict::Passed,
            "failed" => TrialVerdict::Failed,
            "inconclusive" => TrialVerdict::Inconclusive,
            other => {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    format!("a trial verdict {other:?}").into(),
                ));
            }
        })
    }
}

/// An eval as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Eval {
    pub id: String,
    pub artifact_id: String,
    pub pack: String,
    pub hash: String,
    /// The version that carried `hash`, whose cases the eval runs.
    pub version: u32,
    pub build: String,
    /// Who started it (`owner`, `person:<ID>`).
    pub by: String,
    /// The person its runs act for and are paid by.
    pub person: String,
    pub created_at: String,
    pub ended_at: Option<String>,
    pub status: EvalStatus,
}

/// A trial as kept.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Trial {
    pub case: String,
    pub tier: String,
    /// From 1 within its case and tier.
    pub trial: u32,
    /// From 1 within its eval, in the order made.
    pub ordinal: u32,
    pub run_id: Option<String>,
    pub verdict: Option<TrialVerdict>,
    /// What did not hold, or why it is inconclusive; `null` until judged.
    pub report: Value,
    pub credits_milli: Option<i64>,
}

/// A trial to make with its eval.
#[derive(Clone, Debug)]
pub struct NewTrial {
    pub case: String,
    pub tier: String,
    pub trial: u32,
    /// The trial's run.
    pub run: NewEvalRun,
}

/// An eval to make ([`Store::create_eval`]).
#[derive(Clone, Debug)]
pub struct NewEval {
    /// A ULID the caller chose: the trials' scratch stores are named
    /// under it before the eval is made.
    pub id: String,
    pub artifact: ArtifactId,
    pub pack: String,
    pub hash: String,
    pub version: u32,
    pub build: String,
    pub by: String,
    pub person: String,
    /// In order: their `ordinal`s are 1, 2, … in this order.
    pub trials: Vec<NewTrial>,
}

const EVAL_COLS: &str =
    "id, artifact_id, pack, hash, version_n, build, by, person, created_at, ended_at, status";

fn row_to_eval(r: &rusqlite::Row<'_>) -> rusqlite::Result<Eval> {
    let status: String = r.get(10)?;
    Ok(Eval {
        id: r.get(0)?,
        artifact_id: r.get(1)?,
        pack: r.get(2)?,
        hash: r.get(3)?,
        version: r.get(4)?,
        build: r.get(5)?,
        by: r.get(6)?,
        person: r.get(7)?,
        created_at: r.get(8)?,
        ended_at: r.get(9)?,
        status: EvalStatus::parse(&status)?,
    })
}

fn eval_in(c: &Connection, id: &str) -> Result<Option<Eval>> {
    Ok(
        c.prepare_cached(&format!("SELECT {EVAL_COLS} FROM pack_evals WHERE id = ?1"))?
            .query_row(params![id], row_to_eval)
            .optional()?,
    )
}

/// The trials of eval `id`, in the order they were made.
fn trials_in(c: &Connection, id: &str) -> Result<Vec<Trial>> {
    let mut q = c.prepare_cached(
        "SELECT case_name, tier, trial, ordinal, run_id, verdict, report_json,
            credits_milli
         FROM pack_eval_trials WHERE eval_id = ?1 ORDER BY ordinal",
    )?;
    let rows = q.query_map(params![id], |r| {
        let verdict: Option<String> = r.get(5)?;
        let report: Option<String> = r.get(6)?;
        Ok(Trial {
            case: r.get(0)?,
            tier: r.get(1)?,
            trial: r.get(2)?,
            ordinal: r.get(3)?,
            run_id: r.get(4)?,
            verdict: verdict.as_deref().map(TrialVerdict::parse).transpose()?,
            report: report
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null),
            credits_milli: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The runs of `person`'s evals that have not ended.
fn live_eval_runs_in(c: &Connection, person: &str) -> Result<usize> {
    let n: i64 = c
        .prepare_cached(&format!(
            "SELECT COUNT(*) FROM bot_runs
              WHERE person = ?1 AND started_by LIKE 'eval:%' AND status IN {LIVE}"
        ))?
        .query_row(params![person], |r| r.get(0))?;
    Ok(usize::try_from(n).unwrap_or(0))
}

impl Store {
    /// Makes `new`, its trials and their runs in one transaction (see the
    /// [module docs](self)), then keeps of the artifact's pack the newest
    /// `keep` evals that are not running. Answers the eval, the runs made
    /// and the trials, in the trials' order, as the transaction left them.
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact; `invalid_args` for no
    /// trial or no author; [`CODE_TOO_MANY_RUNS`] when the person's runs of
    /// evals that have not ended, with these, would be more than
    /// `max_live`, and nothing is written; a run's refusal
    /// ([`Store::make_eval_run_in`]); the store's.
    pub fn create_eval(
        &self,
        ctx: &AuditCtx,
        new: NewEval,
        max_live: usize,
        keep: usize,
    ) -> Result<(Eval, Vec<Run>, Vec<Trial>)> {
        if new.trials.is_empty() || new.by.is_empty() || new.person.is_empty() {
            return Err(CoreError::invalid(
                "invalid_args",
                "an eval names who starts it, the person it acts for, and a trial",
            ));
        }
        self.with_tx(|tx| {
            tx.query_row(
                "SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                params![new.artifact.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(CoreError::NotFound)?;
            let live = live_eval_runs_in(tx, &new.person)?;
            if live + new.trials.len() > max_live {
                return Err(CoreError::invalid(
                    CODE_TOO_MANY_RUNS,
                    format!(
                        "this eval makes {} runs and you have {live} runs of evals that have \
                         not ended; at most {max_live} may be: ask for fewer trials or tiers, \
                         or start it when they have ended",
                        new.trials.len()
                    ),
                ));
            }
            let now = self.now();
            tx.execute(
                "INSERT INTO pack_evals (id, artifact_id, pack, hash, version_n, build, by,
                    person, created_at, status, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'running',
                    (SELECT COALESCE(MAX(seq), 0) + 1 FROM pack_evals))",
                params![
                    new.id,
                    new.artifact.as_str(),
                    new.pack,
                    new.hash,
                    new.version,
                    new.build,
                    new.by,
                    new.person,
                    now
                ],
            )?;
            let mut runs = Vec::with_capacity(new.trials.len());
            for (i, t) in new.trials.iter().enumerate() {
                let run = self.make_eval_run_in(tx, ctx, &t.run)?;
                tx.execute(
                    "INSERT INTO pack_eval_trials (eval_id, case_name, tier, trial, ordinal,
                        run_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![new.id, t.case, t.tier, t.trial, i + 1, run.id],
                )?;
                runs.push(run);
            }
            prune_in(tx, &new.artifact, &new.pack, keep)?;
            let eval = eval_in(tx, &new.id)?.ok_or(CoreError::NotFound)?;
            let trials = trials_in(tx, &new.id)?;
            Ok((eval, runs, trials))
        })
    }

    /// The eval `id`, when it is kept.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_eval(&self, id: &str) -> Result<Option<Eval>> {
        self.with_read(|c| eval_in(c, id))
    }

    /// The trials of eval `id`, in the order they were made.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_eval_trials(&self, id: &str) -> Result<Vec<Trial>> {
        self.with_read(|c| trials_in(c, id))
    }

    /// The evals of pack `pack` of `artifact`, newest first: in the reverse
    /// of the order they were made.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_evals_of(&self, artifact: &ArtifactId, pack: &str) -> Result<Vec<Eval>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(&format!(
                "SELECT {EVAL_COLS} FROM pack_evals WHERE artifact_id = ?1 AND pack = ?2
                 ORDER BY seq DESC"
            ))?;
            let rows = q.query_map(params![artifact.as_str(), pack], row_to_eval)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Every eval of every pack of `artifact`, newest first: what a listing
    /// of the clax's runs reads its trials' runs from.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_evals_of_artifact(&self, artifact: &ArtifactId) -> Result<Vec<Eval>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(&format!(
                "SELECT {EVAL_COLS} FROM pack_evals WHERE artifact_id = ?1 ORDER BY seq DESC"
            ))?;
            let rows = q.query_map(params![artifact.as_str()], row_to_eval)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The evals that are running, oldest first: what a daemon that starts
    /// follows again.
    ///
    /// # Errors
    /// The store's.
    pub fn running_pack_evals(&self) -> Result<Vec<Eval>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(&format!(
                "SELECT {EVAL_COLS} FROM pack_evals WHERE status = 'running'
                 ORDER BY seq"
            ))?;
            let rows = q.query_map([], row_to_eval)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The evals still to be settled, oldest first: those running, and
    /// those stopped with a trial not yet judged. What a daemon that starts
    /// follows again.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_evals_to_settle(&self) -> Result<Vec<Eval>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(&format!(
                "SELECT {EVAL_COLS} FROM pack_evals
                  WHERE status = 'running' OR EXISTS (
                    SELECT 1 FROM pack_eval_trials t
                     WHERE t.eval_id = pack_evals.id AND t.verdict IS NULL)
                 ORDER BY seq"
            ))?;
            let rows = q.query_map([], row_to_eval)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// What a settle of the evals (`clax_server::pack_evals::settle_due`)
    /// would do now, sorted: the run of each trial not judged whose run
    /// has ended or is no longer kept, and `eval:<id>` for each running
    /// eval with no trial left to judge, which a settle ends. Empty while
    /// every eval to settle waits on runs that have not ended, parked
    /// ones included: what the Worker's alarm is set by.
    ///
    /// # Errors
    /// The store's.
    pub fn pack_evals_ready(&self) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(
                "SELECT t.run_id FROM pack_eval_trials t
                   LEFT JOIN bot_runs r ON r.id = t.run_id
                  WHERE t.verdict IS NULL AND t.run_id IS NOT NULL
                    AND (r.id IS NULL OR r.status IN ('finished', 'gave_up', 'stopped', 'failed'))
                 UNION
                 SELECT 'eval:' || e.id FROM pack_evals e
                  WHERE e.status = 'running' AND NOT EXISTS (
                    SELECT 1 FROM pack_eval_trials t
                     WHERE t.eval_id = e.id AND t.verdict IS NULL)
                 ORDER BY 1",
            )?;
            let rows = q.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Judges the trial of eval `eval` at `ordinal`: `verdict`, `report`
    /// and the credits its run spent, when it was not judged before.
    /// Whether this call judged it.
    ///
    /// # Errors
    /// The store's.
    pub fn keep_trial(
        &self,
        eval: &str,
        ordinal: u32,
        verdict: TrialVerdict,
        report: &Value,
        credits_milli: i64,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "UPDATE pack_eval_trials SET verdict = ?3, report_json = ?4, credits_milli = ?5
                 WHERE eval_id = ?1 AND ordinal = ?2 AND verdict IS NULL",
                params![
                    eval,
                    ordinal,
                    verdict.as_str(),
                    report.to_string(),
                    credits_milli
                ],
            )?;
            Ok(n == 1)
        })
    }

    /// Stops eval `id` in one transaction, as `ctx`: each of its trials'
    /// runs that has not ended is asked to stop ([`Store::cancel_run`]),
    /// and the eval is `cancelled` when it is running. The eval after, and
    /// the runs this call asked to stop, whose drivers are to be told.
    ///
    /// # Errors
    /// `NotFound` for no such eval; the store's, and then nothing changed.
    pub fn cancel_eval(&self, ctx: &AuditCtx, id: &str) -> Result<(Eval, Vec<String>)> {
        self.with_tx(|tx| {
            eval_in(tx, id)?.ok_or(CoreError::NotFound)?;
            let mut stopped = Vec::new();
            for t in trials_in(tx, id)? {
                let Some(rid) = t.run_id else { continue };
                if self.cancel_run_in(tx, ctx, &rid)?.1 {
                    stopped.push(rid);
                }
            }
            tx.execute(
                "UPDATE pack_evals SET status = 'cancelled', ended_at = ?2
                 WHERE id = ?1 AND status = 'running'",
                params![id, self.now()],
            )?;
            let eval = eval_in(tx, id)?.ok_or(CoreError::NotFound)?;
            Ok((eval, stopped))
        })
    }

    /// Ends eval `id` as `status` (`ended` or `cancelled`) when it is
    /// running: the eval as it is after.
    ///
    /// # Errors
    /// `invalid_args` for `running`; `NotFound` for no such eval; the
    /// store's.
    pub fn end_pack_eval(&self, id: &str, status: EvalStatus) -> Result<Eval> {
        if status == EvalStatus::Running {
            return Err(CoreError::invalid(
                "invalid_args",
                "an eval ends ended or cancelled",
            ));
        }
        self.with_tx(|tx| {
            tx.execute(
                "UPDATE pack_evals SET status = ?2, ended_at = ?3
                 WHERE id = ?1 AND status = 'running'",
                params![id, status.as_str(), self.now()],
            )?;
            eval_in(tx, id)?.ok_or(CoreError::NotFound)
        })
    }
}

/// Of `artifact`'s pack `pack`, removes the evals that are settled (not
/// running, every trial judged: none [`Store::pack_evals_to_settle`]
/// follows) but the newest `keep`.
fn prune_in(c: &Connection, artifact: &ArtifactId, pack: &str, keep: usize) -> Result<()> {
    c.execute(
        "DELETE FROM pack_evals WHERE id IN (
            SELECT id FROM pack_evals
             WHERE artifact_id = ?1 AND pack = ?2 AND status <> 'running'
               AND NOT EXISTS (
                 SELECT 1 FROM pack_eval_trials t
                  WHERE t.eval_id = pack_evals.id AND t.verdict IS NULL)
             ORDER BY seq DESC LIMIT -1 OFFSET ?3)",
        params![
            artifact.as_str(),
            pack,
            i64::try_from(keep).unwrap_or(i64::MAX)
        ],
    )?;
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
