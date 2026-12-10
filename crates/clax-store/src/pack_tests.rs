//! The results of packs' tests (`pack_test_results`, migration 74; the Pack
//! API reference, 9.2; the packs design, section 5, "Cases").
//!
//! - **A result** is kept by the pack's hash, the Pack API version its
//!   `pack.json` names and the build that ran its cases
//!   (`clax_pack_run::build_key`), whatever clax carried the pack: a hash's
//!   tests depend only on its files and the build. Its status is `passed`,
//!   `failed` or `inconclusive`, beside the report a refusal shows.
//! - **A decided result is kept as it is.** The same files on the same
//!   build give the same outcome (the cases run on a scratch store, the
//!   clock at `0`, the seed `0`), so a `passed` or `failed` result is never
//!   replaced; an `inconclusive` one is, by the next run.
//! - **Charged.** The compute of a pack's cases is charged to whoever
//!   pays for the suite ([`Store::charge_pack_tests`]) on the pack's tests
//!   line (`crate::credits::tests_line`), through the same ledger as a
//!   run's usage. A kept result runs nothing again, so charges nothing.
//! - **Pruned.** A result some version references on the current build is
//!   kept, and so is one a check of a candidate still checking names (its
//!   hash and build), which no version references until it is accepted.
//!   The others (refused hashes, other builds' results) only spare a
//!   repeat of the same bytes its run, so only the newest `keep_others` of
//!   them are kept ([`Store::keep_pack_test_result`]; the daemon keeps as
//!   many as its static checks' cache holds).

use super::Store;
use crate::credits::{Metered, charge_in};
use clax_core::packs::Payer;
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

/// A test result's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    /// Every case passed (a pack with no case passes).
    Passed,
    /// At least one case failed.
    Failed,
    /// No case failed and at least one could not be decided.
    Inconclusive,
}

impl TestStatus {
    /// Its name as the table keeps it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            TestStatus::Passed => "passed",
            TestStatus::Failed => "failed",
            TestStatus::Inconclusive => "inconclusive",
        }
    }

    fn parse(s: &str) -> rusqlite::Result<TestStatus> {
        Ok(match s {
            "passed" => TestStatus::Passed,
            "failed" => TestStatus::Failed,
            "inconclusive" => TestStatus::Inconclusive,
            other => {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    format!("a test status {other:?}").into(),
                ));
            }
        })
    }
}

/// The result of a pack's tests on a build.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TestResult {
    pub hash: String,
    /// The Pack API version its `pack.json` names, `major.minor`.
    pub clax_pack: String,
    pub build: String,
    pub status: TestStatus,
    /// What a refusal shows of the cases that did not pass.
    pub report: Value,
    pub ran_at: String,
}

fn result_in(
    c: &Connection,
    hash: &str,
    clax_pack: &str,
    build: &str,
) -> Result<Option<TestResult>> {
    Ok(c.prepare_cached(
        "SELECT status, report_json, ran_at FROM pack_test_results
         WHERE hash = ?1 AND clax_pack = ?2 AND build = ?3",
    )?
    .query_row(params![hash, clax_pack, build], |r| {
        let status: String = r.get(0)?;
        let report: String = r.get(1)?;
        Ok(TestResult {
            hash: hash.to_string(),
            clax_pack: clax_pack.to_string(),
            build: build.to_string(),
            status: TestStatus::parse(&status)?,
            report: serde_json::from_str(&report).unwrap_or(Value::Null),
            ran_at: r.get(2)?,
        })
    })
    .optional()?)
}

impl Store {
    /// The result kept for `hash` at Pack API version `clax_pack` on
    /// `build`, when one is.
    ///
    /// # Errors
    /// The database's.
    pub fn pack_test_result(
        &self,
        hash: &str,
        clax_pack: &str,
        build: &str,
    ) -> Result<Option<TestResult>> {
        self.with_read(|c| result_in(c, hash, clax_pack, build))
    }

    /// Keeps a result for `hash` at `clax_pack` on `build`: `status` and
    /// `report`, ran now. It replaces a kept result only when that one is
    /// `inconclusive`; a decided one stays. Answers the result kept after.
    /// Then prunes: of the results no version references on `build` (other
    /// builds' among them) and no check of a candidate still checking
    /// names, only the newest `keep_others` stay, this one
    /// first: newest by the order they were kept in (`seq`, bumped when a
    /// result is replaced), never by `ran_at`, which results kept in one
    /// clock tick share.
    ///
    /// # Errors
    /// The database's, and its refusal of a malformed hash.
    pub fn keep_pack_test_result(
        &self,
        hash: &str,
        clax_pack: &str,
        build: &str,
        status: TestStatus,
        report: &Value,
        keep_others: usize,
    ) -> Result<TestResult> {
        self.with_tx(|tx| self.keep_in(tx, hash, clax_pack, build, status, report, keep_others))
    }

    /// [`Store::keep_pack_test_result`] on `tx`.
    #[allow(clippy::too_many_arguments)]
    fn keep_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        hash: &str,
        clax_pack: &str,
        build: &str,
        status: TestStatus,
        report: &Value,
        keep_others: usize,
    ) -> Result<TestResult> {
        {
            tx.execute(
                "INSERT INTO pack_test_results (hash, clax_pack, build, status, report_json, ran_at, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                         (SELECT COALESCE(MAX(seq), 0) + 1 FROM pack_test_results))
                 ON CONFLICT (hash, clax_pack, build) DO UPDATE SET
                    status = excluded.status, report_json = excluded.report_json,
                    ran_at = excluded.ran_at, seq = excluded.seq
                 WHERE pack_test_results.status = 'inconclusive'",
                params![
                    hash,
                    clax_pack,
                    build,
                    status.as_str(),
                    report.to_string(),
                    self.now()
                ],
            )?;
            let kept = result_in(tx, hash, clax_pack, build)?.ok_or(CoreError::NotFound)?;
            tx.execute(
                "DELETE FROM pack_test_results WHERE (hash, clax_pack, build) IN (
                    SELECT hash, clax_pack, build FROM pack_test_results r
                    WHERE NOT (r.build = ?1
                               AND EXISTS (SELECT 1 FROM pack_versions v WHERE v.hash = r.hash))
                      AND NOT EXISTS (SELECT 1 FROM checks k
                               JOIN candidates c ON c.id = k.candidate_id
                               WHERE c.state = 'checking' AND k.hash = r.hash
                                 AND k.build = r.build)
                    ORDER BY (hash = ?2 AND clax_pack = ?4 AND build = ?1) DESC, seq DESC
                    LIMIT -1 OFFSET ?3)",
                params![
                    build,
                    hash,
                    i64::try_from(keep_others).unwrap_or(i64::MAX),
                    clax_pack
                ],
            )?;
            Ok(kept)
        }
    }

    /// Charges `usage` to `payer` ([`Store::charge_pack_tests`]) and keeps
    /// the result its suite came to ([`Store::keep_pack_test_result`]) in
    /// one transaction, so a suite is never charged without its result
    /// kept, nor kept without its charge: a process stopped before it ran
    /// the suite for nothing it charges, and one stopped after finds the
    /// result and runs nothing again. Answers the credits charged and the
    /// result kept after.
    ///
    /// # Errors
    /// [`Store::charge_pack_tests`]'s and [`Store::keep_pack_test_result`]'s.
    #[allow(clippy::too_many_arguments)]
    pub fn charge_and_keep_pack_test_result(
        &self,
        payer: &Payer,
        usage: &[Metered],
        hash: &str,
        clax_pack: &str,
        build: &str,
        status: TestStatus,
        report: &Value,
        keep_others: usize,
    ) -> Result<(i64, TestResult)> {
        let at = self.now_utc();
        let ov = self.bot_overrides();
        self.with_tx(|tx| {
            let credits = charge_tx(tx, &ov, payer, usage, at)?;
            let kept = self.keep_in(tx, hash, clax_pack, build, status, report, keep_others)?;
            Ok((credits, kept))
        })
    }

    /// The person who made artifact `id` (`artifacts.person`): `None` for
    /// the owner, or for no such artifact.
    ///
    /// # Errors
    /// The database's.
    pub fn artifact_maker(&self, id: &clax_core::ArtifactId) -> Result<Option<String>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT person FROM artifacts WHERE id = ?1",
                params![id.as_str()],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
        })
    }

    /// Charges `usage`, the compute of packs' test cases, to `payer` now:
    /// for a person, rows outside any run; for a ClaxBot run, rows on its
    /// step, counted in the run's `credits_milli` at once, as a library
    /// call's usage is. Answers the credits charged.
    ///
    /// # Errors
    /// The charge's (`unknown_cost_line`, `invalid_usage`); the store's.
    pub fn charge_pack_tests(&self, payer: &Payer, usage: &[Metered]) -> Result<i64> {
        let at = self.now_utc();
        let ov = self.bot_overrides();
        self.with_tx(|tx| charge_tx(tx, &ov, payer, usage, at))
    }
}

/// [`Store::charge_pack_tests`] on `tx`, at `at`, under the overrides `ov`.
fn charge_tx(
    tx: &rusqlite::Transaction<'_>,
    ov: &crate::bot_settings::Overrides,
    payer: &Payer,
    usage: &[Metered],
    at: chrono::DateTime<chrono::Utc>,
) -> Result<i64> {
    let run = match payer {
        Payer::Person(_) => None,
        Payer::Run { run, step, .. } => Some((run.as_str(), *step)),
    };
    let rows = charge_in(tx, ov, payer.person(), run, usage, at)?;
    let credits: i64 = rows.iter().map(|u| u.credits_milli).sum();
    if let Some((run, _)) = run
        && credits != 0
    {
        tx.execute(
            "UPDATE bot_runs SET credits_milli = credits_milli + ?2, updated_at = ?3
              WHERE id = ?1",
            params![run, credits, clax_core::time::stamp(at)],
        )?;
    }
    Ok(credits)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
