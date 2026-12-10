//! The results of packs' tests, and the acceptances of undecided ones
//! (`pack_test_results` and `pack_test_acceptances`, migration 74; the Pack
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
//! - **An acceptance** is the decision of the person who answers for a clax
//!   to publish a hash whose tests could not be decided on a build
//!   ("publish it anyway"): one artifact, one hash, one build, who took it
//!   and when. It needs the kept result to be `inconclusive`
//!   (`not_inconclusive` otherwise), and is recorded as `artifact.update`
//!   with `fields.pack_tests`. Deleting the artifact removes its
//!   acceptances.
//! - **Carried with a copy.** An acceptance holds for the artifact it was
//!   taken on and those its versions pass between: a fork's source (for the
//!   hashes the forked version carries), a draft's app and an app's drafts.
//!   A version that records a hash accepted on one of them only records the
//!   acceptance on its own artifact too ([`carry_in`]), with the original
//!   accepter and `via` (`fork`, `app`, `draft`), audited.
//! - **Pruned.** A result some version references on the current build is
//!   kept. The others (refused hashes, other builds' results) only spare a
//!   repeat of the same bytes its run, so only the newest `keep_others` of
//!   them are kept ([`Store::keep_pack_test_result`]; the daemon keeps as
//!   many as its static checks' cache holds).

use super::Store;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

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

/// An acceptance of a hash's undecided tests on a build, for one clax.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Acceptance {
    pub hash: String,
    pub build: String,
    /// Who took it: `owner` or `person:<ID>`.
    pub by: String,
    pub accepted_at: String,
}

/// The code of an acceptance refused because the hash's tests on the build
/// are not undecided: they passed, failed, or never ran.
pub const CODE_NOT_INCONCLUSIVE: &str = "not_inconclusive";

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
    /// builds' among them), only the newest `keep_others` stay, this one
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
        self.with_tx(|tx| {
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
        })
    }

    /// Accepts, for `id`, the undecided tests of `hash` on `build` as `by`:
    /// a version of `id` that carries the hash then passes the tests on
    /// that build. Accepting again records the later acceptance.
    ///
    /// # Errors
    /// `invalid_args` for no author; `NotFound` for a missing or deleted
    /// artifact; [`CODE_NOT_INCONCLUSIVE`] when the result kept for the
    /// hash on the build is not `inconclusive` (or none is kept).
    pub fn accept_pack_tests(
        &self,
        audit: &AuditCtx,
        id: &ArtifactId,
        hash: &str,
        build: &str,
        by: &str,
    ) -> Result<Acceptance> {
        if by.is_empty() {
            return Err(CoreError::invalid(
                "invalid_args",
                "an acceptance names who takes it",
            ));
        }
        self.with_tx(|tx| {
            tx.query_row(
                "SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                params![id.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(CoreError::NotFound)?;
            let statuses: Vec<String> = tx
                .prepare_cached(
                    "SELECT status FROM pack_test_results WHERE hash = ?1 AND build = ?2",
                )?
                .query_map(params![hash, build], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if statuses.is_empty() || statuses.iter().any(|s| s != "inconclusive") {
                let why = match statuses.iter().find(|s| *s != "inconclusive") {
                    Some(s) => format!("its tests {s} on this build"),
                    None => "its tests have not run on this build".to_string(),
                };
                return Err(CoreError::invalid(
                    CODE_NOT_INCONCLUSIVE,
                    format!("{hash} cannot be published anyway: {why}, and only undecided tests are accepted"),
                ));
            }
            let now = self.now();
            tx.execute(
                "INSERT INTO pack_test_acceptances (artifact_id, hash, build, by, accepted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (artifact_id, hash, build) DO UPDATE SET
                    by = excluded.by, accepted_at = excluded.accepted_at",
                params![id.as_str(), hash, build, by, now],
            )?;
            let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, now.clone()).with(
                "fields",
                json!({"pack_tests": {"hash": hash, "build": build, "accept": true, "by": by}}),
            );
            rec.ids.artifact = Some(id.as_str().to_string());
            self.record_audit(tx, audit, rec)?;
            Ok(Acceptance {
                hash: hash.to_string(),
                build: build.to_string(),
                by: by.to_string(),
                accepted_at: now,
            })
        })
    }

    /// Whether, for `id`, the undecided tests of `hash` on `build` were
    /// accepted.
    ///
    /// # Errors
    /// The database's.
    pub fn pack_tests_accepted(&self, id: &ArtifactId, hash: &str, build: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT 1 FROM pack_test_acceptances
                 WHERE artifact_id = ?1 AND hash = ?2 AND build = ?3",
            )?
            .query_row(params![id.as_str(), hash, build], |_| Ok(()))
            .optional()?
            .is_some())
        })
    }

    /// The acceptance of the undecided tests of `hash` on `build` recorded
    /// on `id`, when there is one: `(by, accepted_at, via)`.
    ///
    /// # Errors
    /// The database's.
    pub fn pack_tests_acceptance(
        &self,
        id: &ArtifactId,
        hash: &str,
        build: &str,
    ) -> Result<Option<(String, String, Option<String>)>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT by, accepted_at, via FROM pack_test_acceptances
                 WHERE artifact_id = ?1 AND hash = ?2 AND build = ?3",
            )?
            .query_row(params![id.as_str(), hash, build], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?)
        })
    }

    /// Whether a version of `id` (copied from `source`, for a fork) that
    /// carries `hash` passes its undecided tests on `build`: accepted on
    /// `id`, on `source`, on `id`'s app (a draft), or on a draft of `id`.
    ///
    /// # Errors
    /// The database's.
    pub fn pack_tests_accepted_for(
        &self,
        id: &ArtifactId,
        source: Option<&ArtifactId>,
        hash: &str,
        build: &str,
    ) -> Result<bool> {
        self.with_read(|c| {
            Ok(!related_in(c, id, source, hash, Some(build))?.is_empty()
                || accepted_in(c, id.as_str(), hash, Some(build))?.is_some())
        })
    }
}

/// The acceptances of `hash` (on `build`, or any) recorded on `id`.
fn accepted_in(
    c: &Connection,
    id: &str,
    hash: &str,
    build: Option<&str>,
) -> Result<Option<String>> {
    Ok(c.prepare_cached(
        "SELECT by FROM pack_test_acceptances
         WHERE artifact_id = ?1 AND hash = ?2 AND (?3 IS NULL OR build = ?3)",
    )?
    .query_row(params![id, hash, build], |r| r.get(0))
    .optional()?)
}

/// The acceptances of `hash` (on `build`, or any build) recorded on an
/// artifact related to `id`, as `(artifact, build, by, via)`: `source` (a
/// fork's, `via` `fork`), `id`'s app when `id` is a draft (`app`), and the
/// live drafts of `id` (`draft`).
fn related_in(
    c: &Connection,
    id: &ArtifactId,
    source: Option<&ArtifactId>,
    hash: &str,
    build: Option<&str>,
) -> Result<Vec<(String, String, String, &'static str)>> {
    let mut related: Vec<(String, &'static str)> = Vec::new();
    if let Some(s) = source {
        related.push((s.as_str().to_string(), "fork"));
    }
    let app: Option<String> = c
        .query_row(
            "SELECT draft_of FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
            params![id.as_str()],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(app) = app {
        related.push((app, "app"));
    }
    let mut stmt = c.prepare_cached(
        "SELECT id FROM artifacts WHERE draft_of = ?1 AND deleted_at IS NULL ORDER BY id",
    )?;
    let drafts: Vec<String> = stmt
        .query_map(params![id.as_str()], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    related.extend(drafts.into_iter().map(|d| (d, "draft")));
    let mut stmt = c.prepare_cached(
        "SELECT build, by FROM pack_test_acceptances
         WHERE artifact_id = ?1 AND hash = ?2 AND (?3 IS NULL OR build = ?3) ORDER BY build",
    )?;
    let mut out = Vec::new();
    for (artifact, via) in related {
        let rows: Vec<(String, String)> = stmt
            .query_map(params![artifact, hash, build], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        out.extend(
            rows.into_iter()
                .map(|(b, by)| (artifact.clone(), b, by, via)),
        );
    }
    Ok(out)
}

/// Records on `id`, in the transaction that records its version carrying
/// `packs`, each acceptance of one of their hashes taken on a related
/// artifact (`source` for a fork; [`related_in`]) that `id` lacks: the
/// original accepter, `via` how it came, audited as `artifact.update` with
/// `fields.pack_tests` naming where it came from.
///
/// # Errors
/// The database's.
pub(crate) fn carry_in(
    st: &Store,
    tx: &rusqlite::Transaction<'_>,
    ctx: &AuditCtx,
    id: &ArtifactId,
    packs: &[clax_core::packs::VersionPack],
    source: Option<&ArtifactId>,
) -> Result<()> {
    for p in packs {
        for (from, build, by, via) in related_in(tx, id, source, &p.hash, None)? {
            let added = tx.execute(
                "INSERT INTO pack_test_acceptances (artifact_id, hash, build, by, accepted_at, via)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
                params![id.as_str(), p.hash, build, by, st.now(), via],
            )?;
            if added == 0 {
                continue;
            }
            let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, st.now()).with(
                "fields",
                json!({"pack_tests": {"hash": p.hash, "build": build, "accept": true, "by": by,
                                      "via": via, "from": from}}),
            );
            rec.ids.artifact = Some(id.as_str().to_string());
            st.record_audit(tx, ctx, rec)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
