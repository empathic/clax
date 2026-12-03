//! A clax's packs in force, and what each hash of a pack brings with it
//! (`pack_approvals` and `pack_texts`, migration 72; the Pack API
//! reference, section 9.1; the packs design, section 5).
//!
//! A pack needs no approval of its own: it is part of the clax. When a
//! version that carries packs is recorded (every way a version is made
//! passes the store's version check, `crate::packs`), each pack of it is
//! kept in the version's own transaction ([`keep_in`]): one row a pack at a
//! hash naming the version that carried it last, the manifest's `needs`
//! and `data`, the hashes of the packs it depends on and the operations it
//! brings to ClaxBot's thread runs, as the check read them
//! ([`clax_core::packs::PackBrought`]), and the text of its files by hash
//! ([`PackTexts`]), so a hash can be served after the version that carried
//! it stops being current. The row names `clax` as who kept it.
//!
//! The state of a hash is computed, never stored ([`HashState`]):
//!
//! - **In force**: the hash the current version carries, while every pack
//!   its row depends on is in force at the hash it names. A version that
//!   drops the pack leaves none in force. A hidden draft has none in force
//!   (it is held to its app).
//! - **Serving**: a hash of the pack an earlier version of the clax
//!   carried. A run pinned to it may still call it; no new run binds it.
//! - **Waiting**: a hash no version of the clax carried.
//!
//! A call of a run pinned to a hash asks [`pack_callable_in`]: one lookup
//! by an index, usable inside the transaction that writes.
//!
//! A person's approval ([`Store::approve_pack`]) changes no hash's state:
//! it rewrites the hash's row, the operations it brings to thread runs
//! among it. A withdrawal ([`Store::withdraw_pack`]) marks rows and
//! changes nothing else; the next version that carries the hash clears
//! the mark.

use super::Store;
use super::bot_runs::Tx;
use super::drafts::is_hidden_in;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::packs::{PackBrought, VersionPack};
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
/// a version of the live artifact carried that hash. One lookup by an
/// index, inside the transaction `tx` (a journaled write's guard). A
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
/// may. It may not when no version of the artifact carried the hash (or
/// the artifact is gone), and when the hash is not the one in force on `id` and the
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
            "the pack {name} at the hash this run is bound to is no longer the clax's"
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
        "SELECT EXISTS (SELECT 1 FROM pack_versions
         WHERE artifact_id = ?1 AND name = ?2 AND hash = ?3)",
    )?
    .query_row(params![id, name, hash], |r| r.get(0))?)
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
    if is_hidden_in(c, id.as_str())? {
        return Ok(BTreeMap::new());
    }
    // Each pack the current version carries, at its hash, with what that
    // hash brought (none when nothing was kept of it).
    let mut stmt = c.prepare_cached(
        "SELECT v.name, v.hash, v.data, a.thread_ops_json, a.deps_json
         FROM pack_versions v
         LEFT JOIN pack_approvals a
           ON a.artifact_id = v.artifact_id AND a.name = v.name AND a.hash = v.hash
         WHERE v.artifact_id = ?1 AND v.version_n = ?2",
    )?;
    let mut best: BTreeMap<String, (BindablePack, Vec<Dep>)> = BTreeMap::new();
    let mut rows = stmt.query(params![id.as_str(), current])?;
    while let Some(r) = rows.next()? {
        let ops: Option<String> = r.get(3)?;
        let deps: Option<String> = r.get(4)?;
        let thread_ops: Vec<String> = match ops {
            Some(ops) => serde_json::from_str(&ops)
                .map_err(|_| corrupt(id.as_str(), "pack_approvals.thread_ops_json"))?,
            None => Vec::new(),
        };
        let deps: Vec<Dep> = match deps {
            Some(deps) => serde_json::from_str(&deps)
                .map_err(|_| corrupt(id.as_str(), "pack_approvals.deps_json"))?,
            None => Vec::new(),
        };
        let pack = BindablePack {
            name: r.get(0)?,
            hash: r.get(1)?,
            version: current,
            data: r.get(2)?,
            thread_ops,
            deps: deps.clone(),
        };
        best.insert(pack.name.clone(), (pack, deps));
    }
    // A pack whose dependency is not in force at the hash it depends on is
    // not in force: removed until nothing changes.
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
    if in_force_in(c, id)?
        .get(name)
        .is_some_and(|p| p.hash == hash)
    {
        return Ok(HashState::InForce);
    }
    Ok(if callable_in(c, id.as_str(), name, hash)? {
        HashState::Serving
    } else {
        HashState::Waiting
    })
}

/// Keeps what each of `brought` brings with version `n` of `id`, whose
/// packs are `packs` (see the [module docs](self)), in the version's
/// transaction `tx` at `now`: a pack's row at its hash names version `n`
/// and what the check read of its `needs`, dependencies and `data`. The
/// operations a hash brings to thread runs are written once, with its
/// first row: what [`PackBrought::thread_ops`] says (its library's reads
/// that do not wait), or what a person's approval of that hash named
/// before; a later version carrying the same hash keeps them.
pub(crate) fn keep_in(
    tx: &rusqlite::Transaction<'_>,
    id: &ArtifactId,
    n: u32,
    packs: &[VersionPack],
    brought: &[PackBrought],
    now: &str,
) -> Result<()> {
    for b in brought {
        let Some(p) = packs.iter().find(|p| p.name == b.name) else {
            continue;
        };
        let deps: Vec<Dep> = b
            .deps
            .iter()
            .map(|(name, hash)| Dep {
                name: name.clone(),
                hash: hash.clone(),
            })
            .collect();
        tx.execute(
            "INSERT INTO pack_approvals (artifact_id, name, hash, version_n, needs_json,
                deps_json, thread_ops_json, data, approved_at, by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'clax')
             ON CONFLICT (artifact_id, name, hash) DO UPDATE SET
                version_n = excluded.version_n, needs_json = excluded.needs_json,
                deps_json = excluded.deps_json, data = excluded.data,
                withdrawn_at = NULL, withdrawn_by = NULL",
            params![
                id.as_str(),
                p.name,
                p.hash,
                n,
                b.needs.to_string(),
                serde_json::to_string(&deps).expect("serialisable"),
                serde_json::to_string(&b.thread_ops).expect("serialisable"),
                p.data,
                now,
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO pack_texts (hash, name, files_json, kept_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                p.hash,
                p.name,
                serde_json::to_string(&b.texts).expect("serialisable"),
                now
            ],
        )?;
    }
    Ok(())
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

    /// The live artifacts whose current version carries a pack nothing was
    /// kept of at its hash ([`keep_in`]), each with that version: those
    /// whose version was recorded before packs were kept with it.
    ///
    /// # Errors
    /// The database's.
    pub fn packs_unkept(&self) -> Result<Vec<(ArtifactId, u32)>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT DISTINCT a.id, a.current_version FROM artifacts a
                 JOIN pack_versions v ON v.artifact_id = a.id AND v.version_n = a.current_version
                 WHERE a.deleted_at IS NULL AND NOT EXISTS (
                     SELECT 1 FROM pack_approvals k
                     WHERE k.artifact_id = v.artifact_id AND k.name = v.name AND k.hash = v.hash)
                 ORDER BY a.id",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, n)| ArtifactId::parse(&id).ok().map(|id| (id, n)))
                .collect())
        })
    }

    /// Keeps what `brought` brings with version `n` of `id` ([`keep_in`])
    /// while `n` is its current version; else nothing. What a check reads
    /// of a version recorded before packs were kept with it.
    ///
    /// # Errors
    /// The database's.
    pub fn keep_brought(&self, id: &ArtifactId, n: u32, brought: &[PackBrought]) -> Result<()> {
        self.with_tx(|tx| {
            if current_in(tx, id).ok() != Some(n) {
                return Ok(());
            }
            let packs = {
                let mut stmt = tx.prepare_cached(
                    "SELECT name, hash, clax_pack, data FROM pack_versions
                     WHERE artifact_id = ?1 AND version_n = ?2",
                )?;
                stmt.query_map(params![id.as_str(), n], |r| {
                    Ok(VersionPack {
                        name: r.get(0)?,
                        hash: r.get(1)?,
                        clax_pack: r.get(2)?,
                        data: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            keep_in(tx, id, n, &packs, brought, &self.now())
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
