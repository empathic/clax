//! The instance's side of each clax's access record once it lives with
//! the clax (the access design of 2026-12-17, "The record during and after
//! the move"): the record moves to the clax's shell object
//! ([`crate::shell_access`]) once, and the instance's own rows of its
//! shares, link and site access become a replica of it.
//!
//! - **The move.** [`Store::export_access`] reads the record from the
//!   instance's rows as the shell object's import takes it;
//!   [`Store::access_moving`] marks the clax before the import, so a
//!   shell object an import made is erased if the clax is deleted however
//!   the move ends, and [`Store::access_moved`] once the import landed
//!   (`clax_access_moved`, migration 77). [`Store::access_due`] lists what
//!   a pass still owes: the live claxen not moved yet, and the deleted ones
//!   whose shell object is not erased yet ([`Store::access_erased`]). With
//!   both empty every clax has moved.
//! - **The replica.** The instance writes its rows only from a shell
//!   object's answer ([`Replica`]), taking only a larger record version
//!   than the one it holds: a route's write of its change in the
//!   transaction of its audit and the answer's version, its own rows alone
//!   for the next version, the whole record past it, and its audit alone
//!   for one the rows hold already ([`Store::answered`]); and the whole
//!   record a shell object sends again from its alarm, audited as taken
//!   from it ([`Store::take_access_replica`]). The shares a GitHub login
//!   still waits on name no one, are not in the record, and stay; once
//!   someone signs in with it, each is added at the shell object and bound
//!   ([`Store::shares_to_bind`]).
//! - **The ticket key.** The key the instance signs tickets with, made from
//!   the platform's random source at its first use and kept in `install`:
//!   each import hands the shell object its public half.

use super::Store;
use super::shell_access::{Import, Record, Replica};
use clax_core::access::SigningKey;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::{ArtifactId, CoreError, Result, new_ulid};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;

/// The `install` key of the seed of the key the instance signs tickets
/// with, in hex.
const TICKET_SEED_KEY: &str = "access_ticket_seed";

/// Where a clax's access record stands at the instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessState {
    /// It moved to its shell object.
    pub moved: bool,
    /// The largest record version the instance's rows took.
    pub version: u64,
}

/// What a pass over every clax still owes ([`Store::access_due`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessDue {
    /// Live claxen whose record has not moved.
    pub moves: Vec<ArtifactId>,
    /// Deleted claxen whose shell object is not erased yet.
    pub erases: Vec<ArtifactId>,
}

impl AccessDue {
    /// Nothing is owed: every clax's record moved.
    pub fn is_empty(&self) -> bool {
        self.moves.is_empty() && self.erases.is_empty()
    }
}

/// The version the instance holds of `aid`'s record; `None` before it moved.
fn held(c: &Connection, aid: &str) -> Result<Option<u64>> {
    Ok(c.prepare_cached(
        "SELECT version FROM clax_access_moved WHERE artifact_id = ?1 AND version IS NOT NULL",
    )?
    .query_row(params![aid], |r| r.get(0))
    .optional()?)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    if s.len() != 64 {
        return None;
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

impl Store {
    /// Whether clax `aid`'s record moved, and the version its rows hold.
    ///
    /// # Errors
    /// `NotFound` for no such clax, or a deleted one.
    pub fn access_state(&self, aid: &ArtifactId) -> Result<AccessState> {
        self.with_read(|c| {
            let live: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL)",
                params![aid.as_str()],
                |r| r.get(0),
            )?;
            if !live {
                return Err(CoreError::NotFound);
            }
            let version = held(c, aid.as_str())?;
            Ok(AccessState {
                moved: version.is_some(),
                version: version.unwrap_or(0),
            })
        })
    }

    /// Clax `aid`'s record as its shell object's import takes it, from the
    /// instance's rows; `hosted` for a hosted instance.
    ///
    /// # Errors
    /// `NotFound` for no such clax, or a deleted one.
    pub fn export_access(&self, aid: &ArtifactId, hosted: bool) -> Result<Import> {
        let access = self
            .clax_access(aid.as_str())?
            .filter(|a| !a.deleted)
            .ok_or(CoreError::NotFound)?;
        // The maker's revision (`viewers.access_revision`) as the record's
        // takedown revision: a maker notice it already holds, still owed
        // across the move, changes nothing at the shell object.
        let (link, listed, takedown_revision): (Option<String>, bool, u64) =
            self.with_read(|c| {
                let (link, listed) = c.query_row(
                    "SELECT link_access, link_listed FROM artifacts WHERE id = ?1",
                    params![aid.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let revision: Option<i64> = match access.maker.as_deref() {
                    None => None,
                    Some(maker) => c
                        .query_row(
                            "SELECT access_revision FROM viewers WHERE public_id = ?1",
                            params![maker],
                            |r| r.get(0),
                        )
                        .optional()?,
                };
                Ok((link, listed, revision.map_or(0, |r| r.max(0) as u64)))
            })?;
        let mut shares: Vec<_> = (access.shares.iter())
            .map(|s| (s.public_id.clone(), s.access))
            .collect();
        shares.sort();
        Ok(Import {
            clax: aid.as_str().to_string(),
            owner: self.owner_public_id()?.unwrap_or_default(),
            hosted,
            record: Record {
                maker: access.maker,
                taken_down: access.taken_down,
                shares,
                link: link.as_deref().and_then(super::hosted::LinkAccess::parse),
                listed: listed && link.is_some(),
                world: access.world,
            },
            takedown_revision,
            instance_key: self.access_ticket_key()?.verifying_key(),
        })
    }

    /// Marks clax `aid`'s record as moving, before its import: from then
    /// on a deleted clax's shell object is owed its erase. Changes nothing
    /// for one moving or moved already.
    pub fn access_moving(&self, aid: &ArtifactId) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO clax_access_moved (artifact_id) VALUES (?1)",
                params![aid.as_str()],
            )?;
            Ok(())
        })
    }

    /// Marks clax `aid`'s record moved to its shell object, once its import
    /// landed, at `version`, the version of the record the import made from
    /// these rows (0 when unknown: the shell object's first change is
    /// larger, and it sends the record until confirmed). It records no
    /// audit: the rows are those the import was made from. Marking it again
    /// never lowers the version.
    pub fn access_moved(&self, aid: &ArtifactId, version: u64) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO clax_access_moved (artifact_id, version) VALUES (?1, ?2)
                 ON CONFLICT (artifact_id) DO UPDATE SET version = MAX(COALESCE(version, 0), ?2)",
                params![aid.as_str(), version as i64],
            )?;
            Ok(())
        })
    }

    /// Forgets clax `aid`'s move once its shell object was erased.
    pub fn access_erased(&self, aid: &ArtifactId) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_access_moved WHERE artifact_id = ?1",
                params![aid.as_str()],
            )?;
            Ok(())
        })
    }

    /// What a pass still owes, at most `limit` of each, by ID: the live
    /// claxen with a version that have not moved (a hidden draft moves at
    /// its first change alone), and the moving or moved ones deleted since,
    /// or gone.
    pub fn access_due(&self, limit: usize) -> Result<AccessDue> {
        self.with_read(|c| {
            let ids = |sql: &str| -> Result<Vec<ArtifactId>> {
                let ids: Vec<String> = c
                    .prepare(sql)?
                    .query_map(params![limit as i64], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(ids
                    .iter()
                    .filter_map(|i| ArtifactId::parse(i).ok())
                    .collect())
            };
            Ok(AccessDue {
                moves: ids("SELECT a.id FROM artifacts a
                      WHERE a.deleted_at IS NULL AND a.hidden = 0 AND a.current_version > 0
                        AND NOT EXISTS (SELECT 1 FROM clax_access_moved m
                                         WHERE m.artifact_id = a.id AND m.version IS NOT NULL)
                      ORDER BY a.id LIMIT ?1")?,
                erases: ids("SELECT m.artifact_id FROM clax_access_moved m
                      WHERE NOT EXISTS (SELECT 1 FROM artifacts a
                                         WHERE a.id = m.artifact_id AND a.deleted_at IS NULL)
                      ORDER BY m.artifact_id LIMIT ?1")?,
            })
        })
    }

    /// Up to `limit` claxen whose record moved, by ID, after `after`.
    pub fn access_moved_after(&self, after: Option<&str>, limit: usize) -> Result<Vec<ArtifactId>> {
        self.with_read(|c| {
            let ids: Vec<String> = c
                .prepare(
                    "SELECT artifact_id FROM clax_access_moved
                      WHERE version IS NOT NULL AND artifact_id > ?1
                      ORDER BY artifact_id LIMIT ?2",
                )?
                .query_map(params![after.unwrap_or(""), limit as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(ids
                .iter()
                .filter_map(|i| ArtifactId::parse(i).ok())
                .collect())
        })
    }

    /// Takes `replica`, a clax's record its shell object sent again, into
    /// the instance's rows when its version is larger than the one they
    /// hold, recording `artifact.update` of its `access_record` (the
    /// versions it went from and to) as the instance's; whether it took it.
    /// A clax that never moved, or was erased, takes nothing.
    pub fn take_access_replica(&self, replica: &Replica) -> Result<bool> {
        self.with_tx(|tx| self.take_replica_in(tx, replica))
    }

    /// Runs `write` (a route's own rows and audit, the change the shell
    /// object answered `replica` to) in one transaction with taking
    /// `replica`. `write` is told whether to write its rows; it records its
    /// audit either way, once, and writes no other row of the clax's
    /// access. With the rows holding version `h`:
    ///
    /// - `replica` is `h + 1`, the record after this change alone: `write`
    ///   writes its rows, and the rows take the version;
    /// - it is larger (a change between was answered but not written):
    ///   `write` writes its rows, then the rows take the whole record;
    /// - it is `h` or smaller (a later change was written first, the record
    ///   it took holds this one): the rows stay, and `write` writes only its
    ///   audit.
    ///
    /// No replica (the change changed nothing there, or the clax keeps no
    /// record there), or a clax that has not moved, runs `write` with its
    /// rows alone.
    ///
    /// # Errors
    /// `write`'s.
    pub(crate) fn answered<T>(
        &self,
        replica: Option<&Replica>,
        write: impl FnOnce(&Transaction<'_>, bool) -> Result<T>,
    ) -> Result<T> {
        self.with_tx(|tx| {
            let Some(r) = replica else {
                return write(tx, true);
            };
            match held(tx, &r.clax)? {
                None => write(tx, true),
                Some(h) if r.version <= h => write(tx, false),
                Some(h) if r.version == h + 1 => {
                    let out = write(tx, true)?;
                    tx.execute(
                        "UPDATE clax_access_moved SET version = ?2 WHERE artifact_id = ?1",
                        params![r.clax, r.version],
                    )?;
                    Ok(out)
                }
                Some(_) => {
                    let out = write(tx, true)?;
                    self.take_replica_in(tx, r)?;
                    Ok(out)
                }
            }
        })
    }

    fn take_replica_in(&self, tx: &Transaction<'_>, r: &Replica) -> Result<bool> {
        let aid = r.clax.as_str();
        let live: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL)",
            params![aid],
            |r| r.get(0),
        )?;
        let Some(from) = held(tx, aid)?.filter(|v| live && *v < r.version) else {
            return Ok(false);
        };
        let rec = &r.record;
        tx.execute(
            "UPDATE artifacts SET link_access = ?2, link_listed = ?3,
                    site_access = CASE WHEN ?4 THEN 'world'
                                       WHEN site_access = 'world' THEN 'private'
                                       ELSE site_access END
              WHERE id = ?1 AND deleted_at IS NULL",
            params![
                aid,
                rec.link.map(super::hosted::LinkAccess::as_str),
                rec.listed && rec.link.is_some(),
                rec.world
            ],
        )?;
        let mut changed = 0;
        let held_shares: Vec<(String, String, String)> = tx
            .prepare(
                "SELECT s.id, v.public_id, s.access FROM artifact_shares s
                   JOIN viewers v ON v.id = s.viewer_id WHERE s.artifact_id = ?1",
            )?
            .query_map(params![aid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, person, access) in &held_shares {
            match rec.shares.iter().find(|(p, _)| p == person) {
                None => {
                    changed +=
                        tx.execute("DELETE FROM artifact_shares WHERE id = ?1", params![id])?;
                }
                Some((_, a)) if a.as_str() != access => {
                    changed += tx.execute(
                        "UPDATE artifact_shares SET access = ?2 WHERE id = ?1",
                        params![id, a.as_str()],
                    )?;
                }
                Some(_) => {}
            }
        }
        for (person, access) in &rec.shares {
            if held_shares.iter().any(|(_, p, _)| p == person) {
                continue;
            }
            changed += tx.execute(
                "INSERT INTO artifact_shares (id, artifact_id, viewer_id, access, created_at)
                 SELECT ?1, ?2, v.id, ?4, ?5 FROM viewers v WHERE v.public_id = ?3",
                params![new_ulid(), aid, person, access.as_str(), self.now()],
            )?;
        }
        if changed > 0 {
            self.visibility_changed();
        }
        tx.execute(
            "UPDATE clax_access_moved SET version = ?2 WHERE artifact_id = ?1",
            params![aid, r.version],
        )?;
        let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, self.now()).with(
            "fields",
            json!({ "access_record": {
                "taken_from": "shell", "from_version": from, "to_version": r.version,
            } }),
        );
        rec.ids.artifact = Some(aid.to_string());
        self.record_audit(tx, &AuditCtx::DAEMON, rec)?;
        Ok(true)
    }

    /// The key the instance signs tickets with, made at its first use.
    pub fn access_ticket_key(&self) -> Result<SigningKey> {
        let kept: Option<String> = self.with_read(|c| {
            Ok(c.query_row(
                "SELECT v FROM install WHERE k = ?1",
                params![TICKET_SEED_KEY],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if let Some(seed) = kept.as_deref().and_then(unhex) {
            return Ok(SigningKey::from_seed(&seed));
        }
        let seed = clax_core::secret::random_bytes::<32>();
        self.with_tx(|tx| {
            // Another first use may have kept one meanwhile: the first wins.
            tx.execute(
                "INSERT OR IGNORE INTO install (k, v) VALUES (?1, ?2)",
                params![TICKET_SEED_KEY, hex(&seed)],
            )?;
            let v: String = tx.query_row(
                "SELECT v FROM install WHERE k = ?1",
                params![TICKET_SEED_KEY],
                |r| r.get(0),
            )?;
            unhex(&v)
                .map(|s| SigningKey::from_seed(&s))
                .ok_or_else(|| CoreError::invalid("corrupt", "the ticket key's seed is malformed"))
        })
    }
}
