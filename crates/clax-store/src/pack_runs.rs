//! What a ClaxBot run needs of a clax's packs (`pack_versions` and
//! `pack_texts`, migration 72; the Pack API reference, section 9).
//!
//! A pack is part of the clax's source. When a version that carries packs
//! is recorded (every way a version is made passes the store's version
//! check, `crate::packs`), the version records, beside each pack's hash,
//! what a run needs of it as the check read the version's files
//! ([`clax_core::packs::PackForRuns`]): the hashes of the packs its library
//! calls and every operation its library defines; and the text of its
//! files by hash ([`PackTexts`], [`texts_in`]), so a run that started with
//! a hash reads it after its version stops being current.
//!
//! - A new run binds the packs of the clax's current version
//!   ([`Store::current_packs`]); a hidden draft's runs bind none (it is held
//!   to its app).
//! - A run pins the hash it started with and keeps it until it ends: a call
//!   of a run pinned to a hash asks [`pack_callable_in`], whether a version
//!   of the clax carried it.
//! - A pinned run may not write once the current version's pack writes a
//!   newer shape of data ([`data_changed`], reference 9.4).

use super::Store;
use super::bot_runs::Tx;
use super::drafts::is_hidden_in;
use clax_core::packs::{PackForRuns, VersionPack};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A pack a pack's library calls, at the hash the same version carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dep {
    pub name: String,
    pub hash: String,
}

/// A pack of a version of a clax, as a run binds it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunPack {
    pub name: String,
    pub hash: String,
    /// The version that carries it: the current one for
    /// [`Store::current_packs`], the newest that carried the hash for
    /// [`Store::pack_at`].
    pub version: u32,
    pub data: u32,
    /// Every operation its library defines (`<pack>.<op>`).
    pub operations: Vec<String>,
    /// The packs its library calls, at the hashes the version carries.
    pub deps: Vec<Dep>,
}

/// The text of a hash's files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackTexts {
    pub hash: String,
    pub name: String,
    pub files: BTreeMap<String, String>,
}

fn corrupt(id: &str, column: &'static str) -> CoreError {
    CoreError::Corrupt {
        artifact_id: id.to_string(),
        column,
        version: None,
    }
}

/// Records the texts of each of `for_runs`, packs of a version being
/// recorded, in its transaction `tx` at `now` (once a hash).
pub(crate) fn texts_in(
    tx: &rusqlite::Transaction<'_>,
    for_runs: &[PackForRuns],
    packs: &[VersionPack],
    now: &str,
) -> Result<()> {
    for f in for_runs {
        let Some(p) = packs.iter().find(|p| p.name == f.name) else {
            continue;
        };
        tx.execute(
            "INSERT OR IGNORE INTO pack_texts (hash, name, files_json, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                p.hash,
                p.name,
                serde_json::to_string(&f.texts).expect("serialisable"),
                now
            ],
        )?;
    }
    Ok(())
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
/// a library's batch, the Pack API reference 9.4); `None` when it may. It
/// may not when no version of the artifact carried the hash (or the
/// artifact is gone), and when the hash is not the current version's and
/// the current version's has a greater `data`: the stored shape changed,
/// and only the newer library writes it (`pack_data_changed`).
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
            "no version of this clax carries the pack {name} at the hash this run started with"
        )));
    }
    let Ok(aid) = ArtifactId::parse(id) else {
        return Ok(None);
    };
    let current = current_in(c, &aid)?;
    Ok(data_changed(
        name,
        current.get(name).map(|p| (p.hash.as_str(), p.data)),
        hash,
        data,
    ))
}

/// The 9.4 rule alone (the Pack API reference): why the pack `name` at
/// `hash`, whose `data` is `data`, may not write given the hash and
/// `data` of the current version's pack (`current`, `None` when it has
/// none): only when the current version carries another hash with a
/// greater `data` (`pack_data_changed`). What [`pack_unwritable_in`]
/// applies, and what the clax's page applies to its version's pack (its
/// pack descriptor; `web/bridge/src/pack/rules.ts` `dataChanged`, held
/// equal by the conformance fixture
/// `crates/clax-pack-run/conformance/page/data.json`).
#[must_use]
pub fn data_changed(
    name: &str,
    current: Option<(&str, u32)>,
    hash: &str,
    data: u32,
) -> Option<String> {
    match current {
        Some((h, d)) if h != hash && d > data => Some(format!(
            "pack_data_changed: the current version's pack {name} writes data version {d}, and \
             this hash writes version {data}: only a library at the newer hash may write"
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

/// The live artifact's current version; `None` when it is missing or
/// deleted.
fn current_version_in(c: &Connection, id: &ArtifactId) -> Result<Option<u32>> {
    Ok(c.query_row(
        "SELECT current_version FROM artifacts WHERE id = ?1 AND deleted_at IS NULL AND current_version > 0",
        params![id.as_str()],
        |r| r.get(0),
    )
    .optional()?)
}

fn run_pack(id: &ArtifactId, r: &rusqlite::Row<'_>) -> Result<RunPack> {
    let deps: String = r.get(4)?;
    let ops: String = r.get(5)?;
    let deps: BTreeMap<String, String> =
        serde_json::from_str(&deps).map_err(|_| corrupt(id.as_str(), "pack_versions.deps_json"))?;
    Ok(RunPack {
        name: r.get(0)?,
        hash: r.get(1)?,
        version: r.get(2)?,
        data: r.get(3)?,
        operations: serde_json::from_str(&ops)
            .map_err(|_| corrupt(id.as_str(), "pack_versions.operations_json"))?,
        deps: deps
            .into_iter()
            .map(|(name, hash)| Dep { name, hash })
            .collect(),
    })
}

/// The packs of `id`'s current version, by name: none for a hidden draft.
fn current_in(c: &Connection, id: &ArtifactId) -> Result<BTreeMap<String, RunPack>> {
    let Some(current) = current_version_in(c, id)? else {
        return Ok(BTreeMap::new());
    };
    if is_hidden_in(c, id.as_str())? {
        return Ok(BTreeMap::new());
    }
    let mut stmt = c.prepare_cached(
        "SELECT name, hash, version_n, data, deps_json, operations_json FROM pack_versions
         WHERE artifact_id = ?1 AND version_n = ?2",
    )?;
    let mut rows = stmt.query(params![id.as_str(), current])?;
    let mut out = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let p = run_pack(id, r)?;
        out.insert(p.name.clone(), p);
    }
    Ok(out)
}

/// How many unended runs on `id` pin each pack hash, by `(name, hash)`:
/// a run's bindings (`bot_runs.bindings_json`) hold a pin
/// `{"pack": {"artifact", "name", "hash", …}}` for each pack it started
/// with.
fn pinned_in(c: &Connection, id: &ArtifactId) -> Result<BTreeMap<(String, String), u32>> {
    fn pins(v: &Value, id: &str, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(m) => {
                if let Some(p) = m.get("pack").and_then(Value::as_object)
                    && p.get("artifact").and_then(Value::as_str) == Some(id)
                    && let (Some(n), Some(h)) = (
                        p.get("name").and_then(Value::as_str),
                        p.get("hash").and_then(Value::as_str),
                    )
                {
                    out.push((n.to_string(), h.to_string()));
                }
                for x in m.values() {
                    pins(x, id, out);
                }
            }
            Value::Array(a) => {
                for x in a {
                    pins(x, id, out);
                }
            }
            _ => {}
        }
    }
    let mut stmt = c.prepare_cached(&format!(
        "SELECT bindings_json FROM bot_runs
         WHERE artifact_id = ?1 AND status IN {}
           AND bindings_json IS NOT NULL",
        super::bot_runs::LIVE
    ))?;
    let mut rows = stmt.query(params![id.as_str()])?;
    let mut out: BTreeMap<(String, String), u32> = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(0)?;
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let mut found = Vec::new();
        pins(&v, id.as_str(), &mut found);
        found.sort();
        found.dedup();
        for k in found {
            *out.entry(k).or_default() += 1;
        }
    }
    Ok(out)
}

impl Store {
    /// The packs of `id`'s current version, in name order: what a new run
    /// binds. None for a hidden draft.
    ///
    /// # Errors
    /// The database's.
    pub fn current_packs(&self, id: &ArtifactId) -> Result<Vec<RunPack>> {
        self.with_read(|c| Ok(current_in(c, id)?.into_values().collect()))
    }

    /// The pack `name` at `hash` on `id`, as the newest version that
    /// carried it records it; `None` when no version did.
    ///
    /// # Errors
    /// The database's.
    pub fn pack_at(&self, id: &ArtifactId, name: &str, hash: &str) -> Result<Option<RunPack>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT name, hash, version_n, data, deps_json, operations_json FROM pack_versions
                 WHERE artifact_id = ?1 AND name = ?2 AND hash = ?3
                 ORDER BY version_n DESC LIMIT 1",
            )?;
            let mut rows = stmt.query(params![id.as_str(), name, hash])?;
            match rows.next()? {
                Some(r) => Ok(Some(run_pack(id, r)?)),
                None => Ok(None),
            }
        })
    }

    /// The packs on `id` unended runs started with, by `(name, hash)`,
    /// with how many runs pin each.
    ///
    /// # Errors
    /// The database's.
    pub fn pinned_packs(&self, id: &ArtifactId) -> Result<BTreeMap<(String, String), u32>> {
        self.with_read(|c| pinned_in(c, id))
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

    /// The text of `hash`'s files, while a version carries it.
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
