//! Approvals of a clax's packs (`pack_approvals` and `pack_texts`,
//! migration 72; the Pack API reference, section 9.1; the packs design,
//! section 5, "Approval").
//!
//! One approval is one pack at one hash: the name, the hash, the version
//! whose files the approver was shown, the manifest's `needs` and `data`,
//! the hashes of the packs it depends on, the operations it brings to
//! ClaxBot's thread runs, who approved it and when. Approving a hash keeps
//! the text of its files by hash ([`PackTexts`]), so what was approved can
//! be shown again after the version that carried it stops being current.
//!
//! The state of a hash is computed, never stored ([`HashState`]):
//!
//! - **Waiting**: no approval names it.
//! - **Withdrawn**: its approval is withdrawn. Withdrawing a pack withdraws
//!   every hash of it; approving a hash again clears that hash's alone.
//! - **In force**: not withdrawn, its name is a pack the current version
//!   carries, it is, among the name's approved hashes not withdrawn, the one
//!   the newest version carried (`pack_versions`), and every pack it depends
//!   on is in force at the hash it was approved with. A newer hash that
//!   waits leaves the older one in force; a version that drops the pack
//!   leaves none in force and withdraws nothing.
//! - **Serving**: approved, not withdrawn and not in force. A run pinned to
//!   it may still call it; no new run binds it.
//!
//! A call of a run pinned to a hash asks [`pack_callable_in`]: one lookup by
//! the table's key, usable inside the transaction that writes.
//!
//! Approving and withdrawing refuse a hidden draft (held to its app) and a
//! deleted artifact; each is recorded as `artifact.update` with
//! `fields.pack_approval`, naming who did it. Deleting the artifact removes
//! its approvals, and a hash's texts once no approval names it.

use super::Store;
use super::bot_runs::Tx;
use super::drafts::is_hidden_in;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A pack a pack depends on, at the hash it was approved with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dep {
    pub name: String,
    pub hash: String,
}

/// What an approval records, as the approver was shown it.
#[derive(Clone, Debug, PartialEq)]
pub struct NewApproval {
    pub name: String,
    pub hash: String,
    /// The version whose files were shown: the current one.
    pub version: u32,
    /// `pack.json`'s `needs`, `{}` when it has none.
    pub needs: Value,
    /// The packs it depends on, in name order.
    pub deps: Vec<Dep>,
    /// The operations (`<pack>.<op>`) it brings to thread runs.
    pub thread_ops: Vec<String>,
    /// Who approves: `owner` or `person:<ID>`.
    pub by: String,
    /// The text of each of the hash's files kept for it, by path from the
    /// pack's directory.
    pub texts: BTreeMap<String, String>,
}

/// One approval of a pack at a hash.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PackApproval {
    pub name: String,
    pub hash: String,
    pub version: u32,
    pub needs: Value,
    pub deps: Vec<Dep>,
    pub thread_ops: Vec<String>,
    pub data: u32,
    pub approved_at: String,
    pub by: String,
    pub withdrawn_at: Option<String>,
    pub withdrawn_by: Option<String>,
}

/// The state of a pack's hash (see the [module docs](self)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HashState {
    Waiting,
    InForce,
    Serving,
    Withdrawn,
}

/// A pack in force, as a run binds it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BindablePack {
    pub name: String,
    pub hash: String,
    /// The newest version that carried it.
    pub version: u32,
    pub data: u32,
    pub thread_ops: Vec<String>,
    /// The packs it depends on, at the hashes it was approved with.
    pub deps: Vec<Dep>,
}

/// The kept text of a hash's files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackTexts {
    pub hash: String,
    pub name: String,
    pub files: BTreeMap<String, String>,
}

const COLS: &str = "name, hash, version_n, needs_json, deps_json, thread_ops_json, data,
    approved_at, by, withdrawn_at, withdrawn_by";

fn corrupt(id: &str, column: &'static str) -> CoreError {
    CoreError::Corrupt {
        artifact_id: id.to_string(),
        column,
        version: None,
    }
}

fn row_to_approval(id: &str, r: &rusqlite::Row<'_>) -> Result<PackApproval> {
    let json = |i: usize, column: &'static str| -> Result<Value> {
        let raw: String = r.get(i)?;
        serde_json::from_str(&raw).map_err(|_| corrupt(id, column))
    };
    let deps = serde_json::from_value(json(4, "pack_approvals.deps_json")?)
        .map_err(|_| corrupt(id, "pack_approvals.deps_json"))?;
    let thread_ops = serde_json::from_value(json(5, "pack_approvals.thread_ops_json")?)
        .map_err(|_| corrupt(id, "pack_approvals.thread_ops_json"))?;
    Ok(PackApproval {
        name: r.get(0)?,
        hash: r.get(1)?,
        version: r.get(2)?,
        needs: json(3, "pack_approvals.needs_json")?,
        deps,
        thread_ops,
        data: r.get(6)?,
        approved_at: r.get(7)?,
        by: r.get(8)?,
        withdrawn_at: r.get(9)?,
        withdrawn_by: r.get(10)?,
    })
}

/// Every approval of `id`, by name, then by when approved.
fn approvals_in(c: &Connection, id: &ArtifactId) -> Result<Vec<PackApproval>> {
    let mut stmt = c.prepare_cached(&format!(
        "SELECT {COLS} FROM pack_approvals WHERE artifact_id = ?1 ORDER BY name, approved_at, hash"
    ))?;
    let mut rows = stmt.query(params![id.as_str()])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(row_to_approval(id.as_str(), r)?);
    }
    Ok(out)
}

/// The approval of `name` at `hash` on `id`: one lookup by the table's key.
fn approval_in(c: &Connection, id: &str, name: &str, hash: &str) -> Result<Option<PackApproval>> {
    let mut stmt = c.prepare_cached(&format!(
        "SELECT {COLS} FROM pack_approvals WHERE artifact_id = ?1 AND name = ?2 AND hash = ?3"
    ))?;
    let mut rows = stmt.query(params![id, name, hash])?;
    match rows.next()? {
        Some(r) => Ok(Some(row_to_approval(id, r)?)),
        None => Ok(None),
    }
}

/// Whether a run pinned to `name` at `hash` on artifact `id` may call it:
/// an approval of that hash exists and is not withdrawn. One lookup by the
/// table's key, inside the transaction `tx` (a journaled write's guard). A
/// pinned dependency is asked the same.
///
/// # Errors
/// The database's.
pub fn pack_callable_in(tx: &Tx<'_>, id: &str, name: &str, hash: &str) -> Result<bool> {
    callable_in(tx.0, id, name, hash)
}

/// Why a run pinned to `name` at `hash`, whose `data` is `data`, may not
/// write through the pack now, inside the transaction `tx` (the guard of
/// a library's batch, the Pack API reference 9.1 and 9.4); `None` when it
/// may. It may not when its approval is withdrawn (or gone with the
/// artifact), and when the hash is not the one in force on `id` and the
/// hash in force has a greater `data`: the stored shape changed, and only
/// the newer library writes it (`pack_data_changed`).
///
/// # Errors
/// The database's.
pub fn pack_unwritable_in(
    tx: &Tx<'_>,
    id: &str,
    name: &str,
    hash: &str,
    data: u32,
) -> Result<Option<String>> {
    unwritable_in(tx.0, id, name, hash, data)
}

fn unwritable_in(
    c: &Connection,
    id: &str,
    name: &str,
    hash: &str,
    data: u32,
) -> Result<Option<String>> {
    if !callable_in(c, id, name, hash)? {
        return Ok(Some(format!(
            "the pack {name}'s approval at the hash this run is bound to was withdrawn"
        )));
    }
    let Ok(aid) = ArtifactId::parse(id) else {
        return Ok(None);
    };
    let in_force = in_force_in(c, &aid)?;
    Ok(data_changed(
        name,
        in_force.get(name).map(|p| (p.hash.as_str(), p.data)),
        hash,
        data,
    ))
}

/// The 9.4 rule alone (the Pack API reference): why the pack `name` at
/// `hash`, whose `data` is `data`, may not write given the hash and
/// `data` in force (`in_force`, `None` when none is): only when another
/// hash is in force with a greater `data` (`pack_data_changed`). What
/// [`pack_unwritable_in`] applies after the approval's own check, and
/// what the clax's page applies to its version's pack (its pack
/// descriptor carries `in_force`; `web/bridge/src/pack/rules.ts`
/// `dataChanged`, held equal by the conformance fixture
/// `crates/clax-pack-run/conformance/page/data.json`).
#[must_use]
pub fn data_changed(
    name: &str,
    in_force: Option<(&str, u32)>,
    hash: &str,
    data: u32,
) -> Option<String> {
    match in_force {
        Some((h, d)) if h != hash && d > data => Some(format!(
            "pack_data_changed: the pack {name} in force writes data version {d}, and this \
             hash writes version {data}: only a library at the newer hash may write"
        )),
        _ => None,
    }
}

fn callable_in(c: &Connection, id: &str, name: &str, hash: &str) -> Result<bool> {
    Ok(c.prepare_cached(
        "SELECT withdrawn_at IS NULL FROM pack_approvals
         WHERE artifact_id = ?1 AND name = ?2 AND hash = ?3",
    )?
    .query_row(params![id, name, hash], |r| r.get(0))
    .optional()?
    .unwrap_or(false))
}

/// The live artifact's current version; `NotFound` when it is missing or
/// deleted.
fn current_in(c: &Connection, id: &ArtifactId) -> Result<u32> {
    c.query_row(
        "SELECT current_version FROM artifacts WHERE id = ?1 AND deleted_at IS NULL AND current_version > 0",
        params![id.as_str()],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(CoreError::NotFound)
}

/// The hash `name` has in version `n` of `id`, when it carries the pack.
fn carried_in(
    c: &Connection,
    id: &ArtifactId,
    n: u32,
    name: &str,
) -> Result<Option<(String, u32)>> {
    Ok(c.prepare_cached(
        "SELECT hash, data FROM pack_versions WHERE artifact_id = ?1 AND version_n = ?2 AND name = ?3",
    )?
    .query_row(params![id.as_str(), n, name], |r| Ok((r.get(0)?, r.get(1)?)))
    .optional()?)
}

/// The packs in force on `id`, by name (see the [module docs](self)).
fn in_force_in(c: &Connection, id: &ArtifactId) -> Result<BTreeMap<String, BindablePack>> {
    let Ok(current) = current_in(c, id) else {
        return Ok(BTreeMap::new());
    };
    // For each pack the current version carries, its approved hash not
    // withdrawn that the newest version carried.
    let mut stmt = c.prepare_cached(
        "SELECT a.name, a.hash, MAX(v.version_n), a.data, a.thread_ops_json, a.deps_json
         FROM pack_approvals a
         JOIN pack_versions v
           ON v.artifact_id = a.artifact_id AND v.name = a.name AND v.hash = a.hash
         WHERE a.artifact_id = ?1 AND a.withdrawn_at IS NULL
           AND a.name IN (SELECT name FROM pack_versions WHERE artifact_id = ?1 AND version_n = ?2)
         GROUP BY a.name, a.hash",
    )?;
    let mut best: BTreeMap<String, (BindablePack, Vec<Dep>)> = BTreeMap::new();
    let mut rows = stmt.query(params![id.as_str(), current])?;
    while let Some(r) = rows.next()? {
        let ops: String = r.get(4)?;
        let deps: String = r.get(5)?;
        let pack = BindablePack {
            name: r.get(0)?,
            hash: r.get(1)?,
            version: r.get(2)?,
            data: r.get(3)?,
            thread_ops: serde_json::from_str(&ops)
                .map_err(|_| corrupt(id.as_str(), "pack_approvals.thread_ops_json"))?,
            deps: Vec::new(),
        };
        let deps: Vec<Dep> = serde_json::from_str(&deps)
            .map_err(|_| corrupt(id.as_str(), "pack_approvals.deps_json"))?;
        let pack = BindablePack {
            deps: deps.clone(),
            ..pack
        };
        let newer = best
            .get(&pack.name)
            .is_none_or(|(b, _)| pack.version > b.version);
        if newer {
            best.insert(pack.name.clone(), (pack, deps));
        }
    }
    // A pack whose dependency is not in force at its approved hash is not
    // in force: removed until nothing changes.
    loop {
        let out: Vec<String> = best
            .iter()
            .filter(|(_, (_, deps))| {
                deps.iter()
                    .any(|d| best.get(&d.name).is_none_or(|(p, _)| p.hash != d.hash))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if out.is_empty() {
            break;
        }
        for name in out {
            best.remove(&name);
        }
    }
    Ok(best.into_iter().map(|(n, (p, _))| (n, p)).collect())
}

/// The state of `name` at `hash` on `id`.
fn state_in(c: &Connection, id: &ArtifactId, name: &str, hash: &str) -> Result<HashState> {
    let Some(a) = approval_in(c, id.as_str(), name, hash)? else {
        return Ok(HashState::Waiting);
    };
    if a.withdrawn_at.is_some() {
        return Ok(HashState::Withdrawn);
    }
    Ok(match in_force_in(c, id)?.get(name) {
        Some(p) if p.hash == hash => HashState::InForce,
        _ => HashState::Serving,
    })
}

fn refuse_draft(c: &Connection, id: &ArtifactId) -> Result<()> {
    if is_hidden_in(c, id.as_str())? {
        return Err(CoreError::invalid(
            "draft",
            "a draft's packs are not approved: approve them on its app",
        ));
    }
    Ok(())
}

fn record(
    st: &Store,
    tx: &rusqlite::Transaction<'_>,
    audit: &AuditCtx,
    id: &ArtifactId,
    fields: Value,
) -> Result<()> {
    let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, st.now()).with("fields", fields);
    rec.ids.artifact = Some(id.as_str().to_string());
    st.record_audit(tx, audit, rec).map(|_| ())
}

impl Store {
    /// Approves `a.name` at `a.hash` on `id` as `a.by`, which must be the
    /// hash the current version, `a.version`, carries, so nobody approves a
    /// text they were not shown; keeps the hash's texts. An approval of a
    /// hash withdrawn before is approved again (its own row alone).
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact; `draft` (invalid) for a
    /// hidden draft; `invalid_args` for no author; [`CoreError::StaleVersion`]
    /// when `a.version` is not current or the current version does not carry
    /// `a.name` at `a.hash`.
    pub fn approve_pack(
        &self,
        audit: &AuditCtx,
        id: &ArtifactId,
        a: &NewApproval,
    ) -> Result<PackApproval> {
        if a.by.is_empty() {
            return Err(CoreError::invalid(
                "invalid_args",
                "an approval names who approves it",
            ));
        }
        self.with_tx(|tx| {
            let current = current_in(tx, id)?;
            refuse_draft(tx, id)?;
            let carried = carried_in(tx, id, current, &a.name)?;
            let Some((_, data)) = carried.filter(|(h, _)| a.version == current && *h == a.hash)
            else {
                return Err(CoreError::StaleVersion { current });
            };
            let now = self.now();
            tx.execute(
                "INSERT INTO pack_approvals (artifact_id, name, hash, version_n, needs_json,
                    deps_json, thread_ops_json, data, approved_at, by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (artifact_id, name, hash) DO UPDATE SET
                    version_n = excluded.version_n, needs_json = excluded.needs_json,
                    deps_json = excluded.deps_json, thread_ops_json = excluded.thread_ops_json,
                    data = excluded.data, approved_at = excluded.approved_at, by = excluded.by,
                    withdrawn_at = NULL, withdrawn_by = NULL",
                params![
                    id.as_str(),
                    a.name,
                    a.hash,
                    current,
                    a.needs.to_string(),
                    serde_json::to_string(&a.deps).expect("serialisable"),
                    serde_json::to_string(&a.thread_ops).expect("serialisable"),
                    data,
                    now,
                    a.by,
                ],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO pack_texts (hash, name, files_json, kept_at) VALUES (?1, ?2, ?3, ?4)",
                params![
                    a.hash,
                    a.name,
                    serde_json::to_string(&a.texts).expect("serialisable"),
                    now
                ],
            )?;
            let fields = json!({"pack_approval": {
                "name": a.name, "hash": a.hash, "version": current, "by": a.by,
                "thread_ops": a.thread_ops,
            }});
            record(self, tx, audit, id, fields)?;
            approval_in(tx, id.as_str(), &a.name, &a.hash)?.ok_or(CoreError::NotFound)
        })
    }

    /// Withdraws every hash of `name` on `id` as `by`; the hashes withdrawn
    /// now (none when nothing was approved or all were withdrawn).
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact; `draft` (invalid) for a
    /// hidden draft; `invalid_args` for no author.
    pub fn withdraw_pack(
        &self,
        audit: &AuditCtx,
        id: &ArtifactId,
        name: &str,
        by: &str,
    ) -> Result<Vec<String>> {
        if by.is_empty() {
            return Err(CoreError::invalid(
                "invalid_args",
                "a withdrawal names who withdraws it",
            ));
        }
        self.with_tx(|tx| {
            current_in(tx, id)?;
            refuse_draft(tx, id)?;
            let now = self.now();
            let mut stmt = tx.prepare_cached(
                "UPDATE pack_approvals SET withdrawn_at = ?3, withdrawn_by = ?4
                 WHERE artifact_id = ?1 AND name = ?2 AND withdrawn_at IS NULL RETURNING hash",
            )?;
            let mut hashes: Vec<String> = stmt
                .query_map(params![id.as_str(), name, now, by], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            hashes.sort();
            if !hashes.is_empty() {
                let fields = json!({"pack_approval": {
                    "withdraw": name, "hashes": hashes, "by": by,
                }});
                record(self, tx, audit, id, fields)?;
            }
            Ok(hashes)
        })
    }

    /// Every approval of `id`'s packs, withdrawn ones too.
    ///
    /// # Errors
    /// `NotFound` for a missing or deleted artifact; the database's.
    pub fn pack_approvals(&self, id: &ArtifactId) -> Result<Vec<PackApproval>> {
        self.with_read(|c| {
            current_in(c, id)?;
            approvals_in(c, id)
        })
    }

    /// The state of `name` at `hash` on `id` (see the [module docs](self)).
    ///
    /// # Errors
    /// The database's.
    pub fn pack_state(&self, id: &ArtifactId, name: &str, hash: &str) -> Result<HashState> {
        self.with_read(|c| state_in(c, id, name, hash))
    }

    /// The packs in force on `id`, in name order: what a new run binds.
    ///
    /// # Errors
    /// The database's.
    pub fn packs_in_force(&self, id: &ArtifactId) -> Result<Vec<BindablePack>> {
        self.with_read(|c| Ok(in_force_in(c, id)?.into_values().collect()))
    }

    /// The `data` of `name`'s hash in force on `id`, when one is
    /// (reference 9.4).
    ///
    /// # Errors
    /// The database's.
    pub fn in_force_data(&self, id: &ArtifactId, name: &str) -> Result<Option<u32>> {
        self.with_read(|c| Ok(in_force_in(c, id)?.get(name).map(|p| p.data)))
    }

    /// Whether a run pinned to `name` at `hash` may call it
    /// ([`pack_callable_in`]).
    ///
    /// # Errors
    /// The database's.
    pub fn pack_callable(&self, id: &ArtifactId, name: &str, hash: &str) -> Result<bool> {
        self.with_read(|c| callable_in(c, id.as_str(), name, hash))
    }

    /// Why a run pinned to `name` at `hash` (whose `data` is `data`) may
    /// not write through it now ([`pack_unwritable_in`]).
    ///
    /// # Errors
    /// The database's.
    pub fn pack_unwritable(
        &self,
        id: &ArtifactId,
        name: &str,
        hash: &str,
        data: u32,
    ) -> Result<Option<String>> {
        self.with_read(|c| unwritable_in(c, id.as_str(), name, hash, data))
    }

    /// The texts kept for `hash`, while an approval names it.
    ///
    /// # Errors
    /// `Corrupt` for a row that does not read; the database's.
    pub fn pack_text(&self, hash: &str) -> Result<Option<PackTexts>> {
        self.with_read(|c| {
            let row: Option<(String, String)> = c
                .query_row(
                    "SELECT name, files_json FROM pack_texts WHERE hash = ?1",
                    params![hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            row.map(|(name, raw)| {
                let files =
                    serde_json::from_str(&raw).map_err(|_| corrupt("", "pack_texts.files_json"))?;
                Ok(PackTexts {
                    hash: hash.to_string(),
                    name,
                    files,
                })
            })
            .transpose()
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
