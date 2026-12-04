//! An artifact's kept state: named states, each a set of parts, in the
//! artifact's own store (table `kept_parts`), apart from its documents. No
//! document operation reads or counts a part except the quota: get, list,
//! query, [`AppData::doc_collections`], [`AppData::copy_out`],
//! [`AppData::seed`], an import's rows, the events a write raises and the
//! `doc.write` audit records never name one. A fork, a restore and a
//! draft's copy leave parts where they are; the artifact's delete removes
//! them with its store.
//!
//! A state's name is one or more path segments joined by `/`
//! ([`clax_core::db::segments`]); a part's name is one segment, not one of
//! [`RESERVED_PART_NAMES`]. A part holds JSON text of at most
//! [`MAX_KEPT_PART_BYTES`] and a version from the artifact's one sequence,
//! as a document's is: above every version the store issued before, and
//! new at each commit that sets the part.
//!
//! Parts are written by transactions ([`AppData::kept_commit`]): each
//! write pins the version it read ([`KeptPin`]), and every write lands or
//! none does. A commit goes through the documents' write path, so an
//! operation ID ([`OpId`](super::OpId)) makes it idempotent, and its new
//! parts count against the artifact's document quota ([`MAX_DOCS`]) with
//! its documents. A commit records no audit record: the store's audit
//! records are its documents' (`doc.write`, `doc.move`), and its caller
//! records the call that made the commit.

use super::{AppData, WriteCtx, next_version};
use crate::docs::{MAX_BATCH, MAX_DOCS, MAX_UNLIMITED_QUERY_BYTES};
use clax_core::db::{invalid_argument, segment_ok, segments};
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

/// Largest JSON text of one part: the 64 KiB a part of run state may hold
/// (the ClaxBot reference's long-lived state, which bounds each part a
/// script commits at 64 KiB).
pub const MAX_KEPT_PART_BYTES: usize = 64 * 1024;

/// Part names a state never holds: `update` is the name of the script's
/// own call on its state, and `then` would make the state a thenable. Any
/// other segment is a part's name, `__proto__` and `constructor` among
/// them.
pub const RESERVED_PART_NAMES: &[&str] = &["update", "then"];

/// One part of a state, as stored. Its `Debug` shows the value's length,
/// never its text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPart {
    pub part: String,
    pub version: u64,
    pub json: String,
}

impl std::fmt::Debug for KeptPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptPart")
            .field("part", &self.part)
            .field("version", &self.version)
            .field("json", &Bytes(self.json.len()))
            .finish()
    }
}

/// A value's length, as `Debug` shows it in place of the value.
struct Bytes(usize);

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}

/// What a write of a commit expects of its part: absent, or at the
/// version it read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptPin {
    Absent,
    At(u64),
}

/// One write of a commit: `part`, expected as `pin`, set to `value` (JSON
/// text) or, with `None`, deleted. On the wire every field is required
/// (`"value": null` deletes) and no other field is taken, so a missing or
/// misspelt `value` is refused rather than read as a delete. Its `Debug`
/// shows the value's length, never its text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptWrite {
    pub part: String,
    pub pin: KeptPin,
    #[serde(deserialize_with = "required")]
    pub value: Option<String>,
}

/// An `Option` field that must be present, `null` or not.
fn required<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    Option::deserialize(d)
}

impl std::fmt::Debug for KeptWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptWrite")
            .field("part", &self.part)
            .field("pin", &self.pin)
            .field("value", &self.value.as_ref().map(|v| Bytes(v.len())))
            .finish()
    }
}

/// A write's outcome: the part's new version, or `None` when the part is
/// absent after the commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptWritten {
    pub part: String,
    pub version: Option<u64>,
}

/// A state's summary: its number of parts, the bytes of their JSON text
/// together, and its latest commit's time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptState {
    pub name: String,
    pub parts: u64,
    pub bytes: u64,
    pub updated_at: String,
}

/// One part of a state as a listing shows it: its name, version, the
/// bytes of its JSON text and its latest commit's time, never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptPartInfo {
    pub name: String,
    pub part: String,
    pub version: u64,
    pub bytes: u64,
    pub updated_at: String,
}

/// `invalid_argument` unless `name` is a state's name.
pub fn check_state_name(name: &str) -> Result<()> {
    segments(name).map(|_| ())
}

/// `invalid_argument` unless `part` is a part's name.
pub fn check_part_name(part: &str) -> Result<()> {
    if !segment_ok(part) {
        return Err(invalid_argument(format!(
            "'{part}' is not a valid part name: one path segment, letters, digits and _ - . ~ : @ + only"
        )));
    }
    if RESERVED_PART_NAMES.contains(&part) {
        return Err(invalid_argument(format!(
            "'{part}' is reserved; name the part otherwise"
        )));
    }
    Ok(())
}

/// `error` as the failure of write `op`, on `part`.
fn at_write(op: usize, part: &str, error: CoreError) -> CoreError {
    CoreError::InBatch {
        op,
        path: part.to_string(),
        error: Box::new(error),
    }
}

/// The checks of a commit's `writes` that need no store: 1 to
/// [`MAX_BATCH`] writes, each a part's name, each part at most once, a
/// pinned version from 1, each value JSON text of at most
/// [`MAX_KEPT_PART_BYTES`].
fn check_writes(writes: &[KeptWrite]) -> Result<()> {
    if writes.is_empty() || writes.len() > MAX_BATCH {
        return Err(invalid_argument(format!(
            "a commit holds 1 to {MAX_BATCH} writes"
        )));
    }
    let mut seen = HashSet::new();
    for (i, w) in writes.iter().enumerate() {
        let fail = |e| at_write(i, &w.part, e);
        check_part_name(&w.part).map_err(fail)?;
        if !seen.insert(w.part.as_str()) {
            return Err(fail(invalid_argument(format!(
                "a commit writes each part at most once; '{}' appears twice",
                w.part
            ))));
        }
        if w.pin == KeptPin::At(0) {
            return Err(fail(invalid_argument(
                "a part's version is at least 1; pin a part that must not exist as absent",
            )));
        }
        if let Some(json) = &w.value {
            if json.len() > MAX_KEPT_PART_BYTES {
                return Err(fail(invalid_argument(format!(
                    "a part holds at most {MAX_KEPT_PART_BYTES} bytes of JSON; '{}' has {}",
                    w.part,
                    json.len()
                ))));
            }
            if serde_json::from_str::<serde::de::IgnoredAny>(json).is_err() {
                return Err(fail(invalid_argument(format!(
                    "the value of '{}' is not JSON text",
                    w.part
                ))));
            }
        }
    }
    Ok(())
}

/// The documents and parts the store holds together, which the quota
/// ([`MAX_DOCS`]) bounds.
pub(super) fn held_in(c: &Connection) -> Result<i64> {
    Ok(c.query_row(
        "SELECT (SELECT COUNT(*) FROM docs) + (SELECT COUNT(*) FROM kept_parts)",
        [],
        |r| r.get(0),
    )?)
}

/// `quota_exceeded` unless `after`, the documents and parts a change
/// leaves, is within [`MAX_DOCS`].
pub(super) fn check_quota(after: i64) -> Result<()> {
    if after > MAX_DOCS {
        return Err(CoreError::invalid(
            "quota_exceeded",
            format!(
                "an artifact's database holds at most {MAX_DOCS} documents and kept parts together; delete some before creating more"
            ),
        ));
    }
    Ok(())
}

impl AppData {
    /// The parts of state `name` named in `parts` that exist (every part
    /// of it with `None`), each with its version and JSON text, in part
    /// name order. A state with no parts reads as no parts.
    ///
    /// # Errors
    /// `invalid_argument` for a name that is not a state's or a part's;
    /// `resource_exhausted` when the parts read hold more than
    /// [`MAX_UNLIMITED_QUERY_BYTES`] of JSON.
    pub fn kept_read(&self, name: &str, parts: Option<&[String]>) -> Result<Vec<KeptPart>> {
        check_state_name(name)?;
        let wanted: Option<BTreeSet<&str>> = match parts {
            Some(ps) => {
                ps.iter().try_for_each(|p| check_part_name(p))?;
                Some(ps.iter().map(String::as_str).collect())
            }
            None => None,
        };
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT part, version, json FROM kept_parts WHERE name = ?1 ORDER BY part",
            )?;
            let mut rows = stmt.query(params![name])?;
            let (mut out, mut bytes) = (Vec::new(), 0usize);
            while let Some(r) = rows.next()? {
                let part: String = r.get(0)?;
                if wanted.as_ref().is_some_and(|w| !w.contains(part.as_str())) {
                    continue;
                }
                let json: String = r.get(2)?;
                bytes += json.len();
                if bytes > MAX_UNLIMITED_QUERY_BYTES {
                    return Err(CoreError::invalid(
                        "resource_exhausted",
                        format!(
                            "the parts of '{name}' hold more than {MAX_UNLIMITED_QUERY_BYTES} bytes; read fewer parts"
                        ),
                    ));
                }
                out.push(KeptPart {
                    part,
                    version: r.get::<_, i64>(1)? as u64,
                    json,
                });
            }
            Ok(out)
        })
    }

    /// Applies `writes` to state `name` in one transaction, made under
    /// `w`: when every pin holds, each set part takes the next version of
    /// the artifact's sequence and the time of the commit, and each
    /// deleted part goes; otherwise nothing is written. Deleting a part
    /// pinned absent that is absent changes nothing. The answer is each
    /// write's outcome, in order. Under an operation ID the store holds,
    /// the answer it gave and nothing written (`key_reused` for another
    /// digest).
    ///
    /// # Errors
    /// `invalid_argument` for a name that is not a state's, or 0 or more
    /// than [`MAX_BATCH`] writes; otherwise the first failing write's
    /// error in [`CoreError::InBatch`], with its index and part name: a
    /// pin that does not hold is [`CoreError::DocConflict`] naming the
    /// part and its current version (`None`, absent), checked for every
    /// write before any is applied; `invalid_argument` for a part's name,
    /// a part written twice, a version pin of 0, or a value that is not
    /// JSON text or is over [`MAX_KEPT_PART_BYTES`]. Then, for the commit
    /// as a whole: `resource_exhausted` when it would leave the state's
    /// values over [`MAX_UNLIMITED_QUERY_BYTES`] together (the most a
    /// whole read returns, so a committed state can always be read
    /// whole); `quota_exceeded` when it creates a part and would leave the
    /// documents and parts more than [`MAX_DOCS`], its deletes counted
    /// whatever their order.
    pub fn kept_commit(
        &self,
        w: &WriteCtx,
        name: &str,
        writes: Vec<KeptWrite>,
    ) -> Result<Vec<KeptWritten>> {
        self.kept_commit_within(w, name, writes, MAX_UNLIMITED_QUERY_BYTES)
    }

    /// [`AppData::kept_commit`] with `budget` bytes for the state's values.
    fn kept_commit_within(
        &self,
        w: &WriteCtx,
        name: &str,
        writes: Vec<KeptWrite>,
        budget: usize,
    ) -> Result<Vec<KeptWritten>> {
        check_state_name(name)?;
        check_writes(&writes)?;
        self.with_write_tx(w, |tx| {
            // The state's value bytes, and the parts made and removed, as
            // the commit leaves them.
            let mut bytes: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(SUM(length(CAST(json AS BLOB))), 0) FROM kept_parts WHERE name = ?1",
                )?
                .query_row(params![name], |r| r.get(0))?;
            let (mut created, mut deleted) = (0i64, 0i64);
            let mut current = Vec::with_capacity(writes.len());
            for (i, kw) in writes.iter().enumerate() {
                let now: Option<(u64, i64)> = tx
                    .prepare_cached(
                        "SELECT version, length(CAST(json AS BLOB)) FROM kept_parts WHERE name = ?1 AND part = ?2",
                    )?
                    .query_row(params![name, kw.part], |r| {
                        Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)?))
                    })
                    .optional()?;
                let version = now.map(|(v, _)| v);
                let holds = match kw.pin {
                    KeptPin::Absent => version.is_none(),
                    KeptPin::At(v) => version == Some(v),
                };
                if !holds {
                    return Err(at_write(
                        i,
                        &kw.part,
                        CoreError::DocConflict {
                            path: kw.part.clone(),
                            current: version,
                        },
                    ));
                }
                bytes += kw.value.as_ref().map_or(0, |v| v.len() as i64)
                    - now.map_or(0, |(_, n)| n);
                match (&kw.value, version) {
                    (Some(_), None) => created += 1,
                    (None, Some(_)) => deleted += 1,
                    _ => {}
                }
                current.push(version);
            }
            if bytes > budget as i64 {
                return Err(CoreError::invalid(
                    "resource_exhausted",
                    format!(
                        "the parts of '{name}' would hold {bytes} bytes, over the {budget} a state may hold; delete or shrink some"
                    ),
                ));
            }
            if created > 0 {
                check_quota(held_in(tx)? + created - deleted)?;
            }
            let at = self.now();
            let mut out = Vec::with_capacity(writes.len());
            for (kw, now) in writes.into_iter().zip(current) {
                let version = match kw.value {
                    Some(json) => {
                        let version = next_version(tx, now.unwrap_or(0))?;
                        tx.prepare_cached(
                            "INSERT INTO kept_parts (name, part, json, version, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT(name, part) DO UPDATE SET json = excluded.json,
                               version = excluded.version, updated_at = excluded.updated_at",
                        )?
                        .execute(params![name, kw.part, json, version as i64, at])?;
                        Some(version)
                    }
                    None => {
                        if now.is_some() {
                            tx.prepare_cached(
                                "DELETE FROM kept_parts WHERE name = ?1 AND part = ?2",
                            )?
                            .execute(params![name, kw.part])?;
                        }
                        None
                    }
                };
                out.push(KeptWritten {
                    part: kw.part,
                    version,
                });
            }
            Ok(out)
        })
    }

    /// Each state that holds a part, in name order, with its number of
    /// parts, the bytes of their JSON text and its latest commit's time.
    pub fn kept_states(&self) -> Result<Vec<KeptState>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT name, COUNT(*), SUM(length(CAST(json AS BLOB))), MAX(updated_at)
                 FROM kept_parts GROUP BY name ORDER BY name",
            )?;
            Ok(stmt
                .query_map([], |r| {
                    Ok(KeptState {
                        name: r.get(0)?,
                        parts: r.get::<_, i64>(1)? as u64,
                        bytes: r.get::<_, i64>(2)? as u64,
                        updated_at: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Every part of every state, by state name then part name, without
    /// its value ([`KeptPartInfo`]).
    pub fn kept_index(&self) -> Result<Vec<KeptPartInfo>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT name, part, version, length(CAST(json AS BLOB)), updated_at
                 FROM kept_parts ORDER BY name, part",
            )?;
            Ok(stmt
                .query_map([], |r| {
                    Ok(KeptPartInfo {
                        name: r.get(0)?,
                        part: r.get(1)?,
                        version: r.get::<_, i64>(2)? as u64,
                        bytes: r.get::<_, i64>(3)? as u64,
                        updated_at: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Removes every part of state `name`, and says how many there were.
    ///
    /// # Errors
    /// `invalid_argument` for a name that is not a state's.
    pub fn kept_delete(&self, name: &str, audit: &super::AuditEnv) -> Result<u64> {
        check_state_name(name)?;
        self.with_tx(|tx| {
            let parts = tx.execute("DELETE FROM kept_parts WHERE name = ?1", params![name])? as u64;
            if parts > 0 {
                let rec = clax_core::audit::AuditRecord::new(
                    clax_core::audit::AuditKind::KeptDelete,
                    self.now().as_str(),
                )
                .with("name", name)
                .with("parts", parts);
                let aid = AppData::artifact_in(tx)?;
                super::record_in(tx, audit, aid.as_deref(), rec)?;
            }
            Ok(parts)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
