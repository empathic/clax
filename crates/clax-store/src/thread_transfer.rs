//! A live page's thread re-filed onto another page ([`crate::site`]) when
//! either page's threads are held by a store of the artifact's own
//! ([`crate::thread_rows`]): the thread's rows cross from the store that
//! holds them to the store of its new page, exactly once, and a stop at
//! any step resumes.
//!
//! The re-filing's transaction at the instance writes everything of its
//! own (the copied versions, watches, inbox items, questions, approval
//! requests, the move's audit record) and, for each thread that crosses, a
//! transfer (`thread_transfers`) naming the thread, the page it leaves,
//! the page it goes to and what its rows become there ([`Rewrite`]: its
//! page, snapshot version, anchor, path, version links and the
//! `thread_moves` row of the move). A re-filing whose two pages' threads
//! are both the instance's rewrites the rows in place, in its own
//! transaction, as it always did, and writes no transfer.
//!
//! Where the rows are, and where they go, is read when the transfer is
//! carried, not when it is planned: the instance's store when the page's
//! threads have not moved, else the page's own store. The host carries
//! each transfer (`clax_http::thread_host::MovingThreads::carry_transfers`),
//! each step idempotent:
//!
//! 1. [`Store::take_thread_out`] at the store that holds the thread: in
//!    one transaction, its rows ([`THREAD_ONE`]) are deleted there and kept
//!    as a parcel (`thread_parcels`), which a repeat answers again. This
//!    is the fence: a write of the thread made before it is in the
//!    parcel, one after it finds no thread. At the instance, the thread's
//!    summary is written in the same transaction, so the instance reads it
//!    while it crosses.
//! 2. [`Rewrite::apply`] makes the parcel's rows those of the new page.
//! 3. [`Store::take_thread_in`] at the new page's store takes them in; a
//!    store that holds the thread already took them, and a repeat changes
//!    nothing. At the instance, the thread's summary goes and its row
//!    takes the summary's delivery (`sent_to_agent`, `target_session_id`,
//!    the instance's to decide).
//! 4. [`Store::thread_arrived`] at the instance: the summary names the new
//!    page, with the rewritten facts, and a new page whose threads moved
//!    is told the instance's delivery of it (`thread.delivery`).
//! 5. [`Store::drop_thread_parcel`] at the store it left, then
//!    [`Store::thread_transfer_done`] at the instance.
//!
//! The thread's clip is copied by the re-filing itself, at the instance's
//! content store, which every store of the deployment shares. Rows the
//! instance keeps that name the thread by its ID alone (`feedback`,
//! `batch_threads`, `job_threads`, inbox items) need nothing: the ID does
//! not change.

use crate::Store;
use crate::clax_rows::{Cell, ClaxRows, ClaxTable, TableRows, Take, select, take_in_as};
use crate::thread_rows::{held_in, moved_in, put_summary_in, summary_in};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// The tables one thread's rows are in, `?1` its ID, in the order a
/// store takes them in: [`crate::thread_rows::THREAD_TABLES`], each
/// selected by the thread rather than its artifact.
pub const THREAD_ONE: &[ClaxTable] = &[
    ClaxTable {
        name: "viewers",
        rows: "id IN (SELECT viewer_id FROM viewer_threads WHERE thread_id = ?1)",
        take: Take::Put,
        why: "the viewers whose looks at it cross: taken in only where missing",
    },
    ClaxTable {
        name: "threads",
        rows: "id = ?1",
        take: Take::Replace,
        why: "the thread",
    },
    ClaxTable {
        name: "comments",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "its comments",
    },
    ClaxTable {
        name: "mentions",
        rows: "comment_id IN (SELECT id FROM comments WHERE thread_id = ?1)",
        take: Take::Replace,
        why: "who its comments mention",
    },
    ClaxTable {
        name: "page_authors",
        rows: "kind = 'comment' AND id IN (SELECT id FROM comments WHERE thread_id = ?1)",
        take: Take::Replace,
        why: "the page's authors its comments carry",
    },
    ClaxTable {
        name: "version_threads",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "the versions that addressed it",
    },
    ClaxTable {
        name: "viewer_threads",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "each viewer's last look at it",
    },
    ClaxTable {
        name: "thread_moves",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "where it came from",
    },
    ClaxTable {
        name: "comment_keys",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "the Idempotency-Keys it and its comments were written under",
    },
    ClaxTable {
        name: "live_pending",
        rows: "thread_id = ?1",
        take: Take::Replace,
        why: "its pending address",
    },
    ClaxTable {
        name: "live_picks",
        rows: "thread_id = ?1",
        take: Take::Put,
        why: "the pick it was made from: taken in only where its new page has no pick of \
              that ID, as a re-filing at the instance keeps the page's own",
    },
];

/// The `thread_moves` row a re-filing adds for a thread that crosses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveRow {
    pub id: String,
    pub from_artifact_id: String,
    pub from_url: String,
    pub to_artifact_id: String,
    pub to_url: String,
    pub moved_by: String,
    pub kind: String,
    pub rule_id: Option<String>,
    pub created_at: String,
}

/// What a crossing thread's rows become on its new page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rewrite {
    /// The new page.
    pub to: String,
    pub version_n: u32,
    pub anchor_json: String,
    pub live_path: Option<String>,
    /// When the thread changes page, each version of the page it leaves
    /// that addressed it with its number on the new page: a link to a
    /// version not listed is not carried. `None` when it stays on its
    /// page (a new path or route), and its links stay as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<Vec<(u32, u32)>>,
    pub moved: MoveRow,
}

/// A transfer the instance owes ([module docs](self)).
#[derive(Clone, Debug, PartialEq)]
pub struct Transfer {
    pub thread_id: String,
    pub transfer_id: String,
    pub from: ArtifactId,
    pub to: ArtifactId,
    /// The new page's store took the rows in (step 4 done).
    pub arrived: bool,
    pub rewrite: Rewrite,
}

/// A thread's rows as they cross ([`Store::take_thread_out`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadParcel {
    pub transfer_id: String,
    pub thread_id: String,
    /// The page the rows are of: the one they left, until
    /// [`Rewrite::apply`] makes them the new page's.
    pub artifact_id: String,
    pub rows: ClaxRows,
}

/// One step of a transfer at a store, as a host sends it
/// ([`Store::carry_step`]).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum CarryStep {
    /// [`Store::take_thread_out`].
    TakeOut {
        transfer_id: String,
        thread_id: String,
    },
    /// [`Store::take_thread_in`].
    TakeIn { parcel: Box<ThreadParcel> },
    /// [`Store::drop_thread_parcel`].
    DropParcel { transfer_id: String },
}

/// What a [`CarryStep`] answers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "carried", rename_all = "snake_case")]
pub enum Carried {
    /// The rows taken out; `None` when the store holds neither the thread
    /// nor its parcel (the thread was deleted).
    Parcel { parcel: Option<Box<ThreadParcel>> },
    /// Taken in, or dropped.
    Done,
}

/// The cell of column `col` of `row` in `t`.
fn cell<'a>(t: &TableRows, row: &'a [Cell], col: &str) -> Option<&'a Cell> {
    t.columns.iter().position(|c| c == col).map(|i| &row[i])
}

/// Sets column `col` of every row of `t` to `v`.
fn set_all(t: &mut TableRows, col: &str, v: &Cell) {
    if let Some(i) = t.columns.iter().position(|c| c == col) {
        for row in &mut t.rows {
            row[i] = v.clone();
        }
    }
}

fn opt(v: &Option<String>) -> Cell {
    v.clone().map_or(Cell::Null, Cell::Text)
}

impl Rewrite {
    /// Makes `parcel`'s rows those of the new page: the thread's page,
    /// snapshot version, anchor and path; its version links renumbered
    /// onto the new page (those not in [`Rewrite::versions`] dropped), its
    /// pending address and pick on the new page, and the move's
    /// `thread_moves` row added.
    ///
    /// # Errors
    /// `clax_rows` (invalid) for a parcel whose rows lack a table of
    /// [`THREAD_ONE`].
    pub fn apply(&self, parcel: &mut ThreadParcel) -> Result<()> {
        let to = Cell::Text(self.to.clone());
        let mut seen = std::collections::HashSet::new();
        for t in &mut parcel.rows.tables {
            match t.table.as_str() {
                "threads" => {
                    set_all(t, "artifact_id", &to);
                    set_all(t, "version_n", &Cell::Integer(i64::from(self.version_n)));
                    set_all(t, "anchor_json", &Cell::Text(self.anchor_json.clone()));
                    set_all(t, "live_path", &opt(&self.live_path));
                }
                "version_threads" => {
                    if let Some(map) = &self.versions {
                        let n_at = t.columns.iter().position(|c| c == "version_n");
                        let rows = std::mem::take(&mut t.rows);
                        for mut row in rows {
                            let n = n_at.and_then(|i| match row[i] {
                                Cell::Integer(n) => u32::try_from(n).ok(),
                                _ => None,
                            });
                            let Some(m) = n.and_then(|n| {
                                map.iter().find(|(from, _)| *from == n).map(|(_, m)| *m)
                            }) else {
                                continue;
                            };
                            if let Some(i) = n_at {
                                row[i] = Cell::Integer(i64::from(m));
                            }
                            if seen.insert(m) {
                                t.rows.push(row);
                            }
                        }
                        set_all(t, "artifact_id", &to);
                    }
                }
                "live_pending" | "live_picks" => set_all(t, "artifact_id", &to),
                "thread_moves" => {
                    let m = &self.moved;
                    let row = t
                        .columns
                        .iter()
                        .map(|c| match c.as_str() {
                            "id" => Cell::Text(m.id.clone()),
                            "thread_id" => Cell::Text(parcel.thread_id.clone()),
                            "from_artifact_id" => Cell::Text(m.from_artifact_id.clone()),
                            "from_url" => Cell::Text(m.from_url.clone()),
                            "to_artifact_id" => Cell::Text(m.to_artifact_id.clone()),
                            "to_url" => Cell::Text(m.to_url.clone()),
                            "moved_by" => Cell::Text(m.moved_by.clone()),
                            "kind" => Cell::Text(m.kind.clone()),
                            "rule_id" => opt(&m.rule_id),
                            "created_at" => Cell::Text(m.created_at.clone()),
                            _ => Cell::Null,
                        })
                        .collect();
                    let had = t
                        .rows
                        .iter()
                        .any(|r| cell(t, r, "id") == Some(&Cell::Text(m.id.clone())));
                    if !had {
                        t.rows.push(row);
                    }
                }
                _ => {}
            }
        }
        for want in THREAD_ONE {
            if !parcel.rows.tables.iter().any(|t| t.table == want.name) {
                return Err(CoreError::invalid(
                    "clax_rows",
                    format!("a thread's parcel lacks '{}'", want.name),
                ));
            }
        }
        parcel.artifact_id = self.to.clone();
        Ok(())
    }
}

/// Whether thread `tid` has a transfer the instance has not finished.
pub(crate) fn pending_in(c: &Connection, tid: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT EXISTS (SELECT 1 FROM thread_transfers WHERE thread_id = ?1)")?
            .query_row(params![tid], |r| r.get(0))?,
    )
}

/// Whether thread `tid` is crossing to artifact `aid` ([`Transfer::to`]).
pub(crate) fn crossing_to_in(c: &Connection, tid: &str, aid: &str) -> Result<bool> {
    Ok(c.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM thread_transfers
                             WHERE thread_id = ?1 AND to_artifact_id = ?2)",
    )?
    .query_row(params![tid, aid], |r| r.get(0))?)
}

/// Records, in a re-filing's transaction `tx`, that thread `tid` crosses
/// from page `from` as `rewrite` says.
///
/// # Errors
/// `Conflict` while the thread has a transfer not finished.
pub(crate) fn plan_in(
    tx: &Connection,
    tid: &str,
    from: &str,
    rewrite: &Rewrite,
    now: &str,
) -> Result<()> {
    if pending_in(tx, tid)? {
        return Err(CoreError::Conflict { current: 0 });
    }
    tx.execute(
        "INSERT INTO thread_transfers
           (thread_id, transfer_id, from_artifact_id, to_artifact_id, state, rewrite_json, created_at)
         VALUES (?1, ?2, ?3, ?4, 'planned', ?5, ?6)",
        params![
            tid,
            clax_core::ids::new_ulid(),
            from,
            rewrite.to,
            serde_json::to_string(rewrite).expect("a rewrite serialises"),
            now
        ],
    )?;
    Ok(())
}

fn transfer_in(c: &Connection, tid: &str) -> Result<Option<Transfer>> {
    let row: Option<(String, String, String, String, String)> = c
        .query_row(
            "SELECT transfer_id, from_artifact_id, to_artifact_id, state, rewrite_json
               FROM thread_transfers WHERE thread_id = ?1",
            params![tid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((transfer_id, from, to, state, rewrite)) = row else {
        return Ok(None);
    };
    let corrupt = || CoreError::Corrupt {
        artifact_id: from.clone(),
        column: "rewrite_json",
        version: None,
    };
    Ok(Some(Transfer {
        thread_id: tid.to_string(),
        transfer_id,
        from: ArtifactId::parse(&from)?,
        to: ArtifactId::parse(&to)?,
        arrived: state == "arrived",
        rewrite: serde_json::from_str(&rewrite).map_err(|_| corrupt())?,
    }))
}

fn parcel_in(c: &Connection, transfer_id: &str) -> Result<Option<ThreadParcel>> {
    let row: Option<(String, String, String)> = c
        .query_row(
            "SELECT thread_id, artifact_id, rows_json FROM thread_parcels WHERE transfer_id = ?1",
            params![transfer_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((thread_id, artifact_id, rows)) = row else {
        return Ok(None);
    };
    let rows = serde_json::from_str(&rows).map_err(|_| CoreError::Corrupt {
        artifact_id: artifact_id.clone(),
        column: "rows_json",
        version: None,
    })?;
    Ok(Some(ThreadParcel {
        transfer_id: transfer_id.to_string(),
        thread_id,
        artifact_id,
        rows,
    }))
}

/// Inserts `rows` of one table of [`THREAD_ONE`] taken in only where
/// missing (`INSERT OR IGNORE`).
fn put_missing(tx: &rusqlite::Transaction<'_>, rows: &TableRows) -> Result<()> {
    let known: Vec<String> = tx
        .prepare_cached("SELECT name FROM pragma_table_info(?1)")?
        .query_map(params![rows.table], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(c) = rows.columns.iter().find(|c| !known.contains(c)) {
        return Err(CoreError::invalid(
            "clax_rows",
            format!("'{}' has no column '{c}'", rows.table),
        ));
    }
    let cols = rows
        .columns
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let marks = (1..=rows.columns.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = tx.prepare(&format!(
        "INSERT OR IGNORE INTO \"{}\" ({cols}) VALUES ({marks})",
        rows.table
    ))?;
    for row in &rows.rows {
        if row.len() != rows.columns.len() {
            return Err(CoreError::invalid(
                "clax_rows",
                format!("a row of '{}' has the wrong width", rows.table),
            ));
        }
        stmt.execute(rusqlite::params_from_iter(row.iter()))?;
    }
    Ok(())
}

impl Store {
    /// The threads whose transfers the instance has not finished, oldest
    /// first, up to `limit`.
    pub fn thread_transfers_due(&self, limit: usize) -> Result<Vec<String>> {
        self.with_read(|c| {
            Ok(c.prepare(
                "SELECT thread_id FROM thread_transfers ORDER BY created_at, thread_id LIMIT ?1",
            )?
            .query_map(params![limit as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Thread `tid`'s transfer not finished, if any.
    pub fn thread_transfer(&self, tid: &str) -> Result<Option<Transfer>> {
        self.with_read(|c| transfer_in(c, tid))
    }

    /// Whether a re-filed thread is crossing onto page `aid`, which then
    /// holds it, though its rows have not arrived.
    pub fn threads_crossing_to(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM thread_transfers WHERE to_artifact_id = ?1)",
                params![aid.as_str()],
                |r| r.get(0),
            )?)
        })
    }

    /// The parcel of transfer `transfer_id` this store keeps, if any.
    pub fn thread_parcel(&self, transfer_id: &str) -> Result<Option<ThreadParcel>> {
        self.with_read(|c| parcel_in(c, transfer_id))
    }

    /// Step 1 ([module docs](self)): takes thread `tid` of artifact `aid`
    /// out of this store for transfer `transfer_id`, in one transaction:
    /// its rows are kept as the transfer's parcel and deleted, and at the
    /// instance (a store that does not hold `aid`'s threads as their own)
    /// its summary is written. A repeat answers the same parcel. `None`
    /// when this store holds neither the thread (of `aid`) nor the parcel.
    ///
    /// # Errors
    /// The database's.
    pub fn take_thread_out(
        &self,
        aid: &ArtifactId,
        transfer_id: &str,
        tid: &str,
    ) -> Result<Option<ThreadParcel>> {
        let now = self.now();
        self.with_tx(|tx| {
            if let Some(p) = parcel_in(tx, transfer_id)? {
                return Ok(Some(p));
            }
            let id = aid.as_str();
            let here: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM threads WHERE id = ?1 AND artifact_id = ?2)",
                params![tid, id],
                |r| r.get(0),
            )?;
            if !here {
                return Ok(None);
            }
            let tables = THREAD_ONE
                .iter()
                .map(|t| select(tx, t, Some(tid), &[&tid]))
                .collect::<Result<_>>()?;
            let rows = ClaxRows { tables };
            if !held_in(tx, id)? {
                // The instance: what it reads of the thread while it
                // crosses, and once it is held elsewhere.
                put_summary_in(tx, tid, summary_in(tx, tid)?.as_ref(), false)?;
            }
            for t in THREAD_ONE
                .iter()
                .rev()
                .filter(|t| t.take == Take::Replace || t.name == "live_picks")
            {
                tx.execute(
                    &format!("DELETE FROM \"{}\" WHERE {}", t.name, t.rows),
                    params![tid],
                )?;
            }
            // Its own store tells the instance nothing of a thread that
            // left: the instance writes what it reads of it.
            tx.execute(
                "DELETE FROM threads_dirty WHERE thread_id = ?1",
                params![tid],
            )?;
            tx.execute(
                "INSERT INTO thread_parcels (transfer_id, thread_id, artifact_id, rows_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    transfer_id,
                    tid,
                    id,
                    serde_json::to_string(&rows).expect("rows serialise"),
                    now
                ],
            )?;
            Ok(Some(ThreadParcel {
                transfer_id: transfer_id.to_string(),
                thread_id: tid.to_string(),
                artifact_id: id.to_string(),
                rows,
            }))
        })
    }

    /// Step 3 ([module docs](self)): takes `parcel`, rows of one thread of
    /// artifact `aid` made the new page's ([`Rewrite::apply`]), in, in one
    /// transaction. A store that holds the thread already took them in,
    /// and nothing changes. At the instance, which keeps a summary of the
    /// thread while another store holds it, the row takes the summary's
    /// `sent_to_agent` and `target_session_id` and the summary goes.
    ///
    /// # Errors
    /// `clax_rows` (invalid) for rows of another thread or artifact, or a
    /// table [`THREAD_ONE`] lacks; `threads_moved` (invalid) at the
    /// instance for an artifact whose threads another store holds; the
    /// database's.
    pub fn take_thread_in(&self, aid: &ArtifactId, parcel: &ThreadParcel) -> Result<()> {
        self.with_tx(|tx| {
            let id = aid.as_str();
            let tid = parcel.thread_id.as_str();
            let bad = |m: &str| CoreError::invalid("clax_rows", m.to_string());
            if parcel.artifact_id != id {
                return Err(bad("a parcel of another artifact's thread"));
            }
            let held: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM threads WHERE id = ?1)",
                params![tid],
                |r| r.get(0),
            )?;
            if held {
                return Ok(());
            }
            if !held_in(tx, id)? && moved_in(tx, id)? {
                return Err(CoreError::invalid(
                    "threads_moved",
                    "this artifact's threads are held by its own store",
                ));
            }
            for t in &parcel.rows.tables {
                if t.key.as_deref() != Some(tid) {
                    return Err(bad("rows of another thread"));
                }
                if t.table == "threads"
                    && t.rows.iter().any(|r| {
                        cell(t, r, "id") != Some(&Cell::Text(tid.to_string()))
                            || cell(t, r, "artifact_id") != Some(&Cell::Text(id.to_string()))
                    })
                {
                    return Err(bad("a thread row of another thread or artifact"));
                }
            }
            tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
            for t in &parcel.rows.tables {
                let spec = THREAD_ONE
                    .iter()
                    .find(|s| s.name == t.table)
                    .ok_or_else(|| bad("a table a thread's parcel does not carry"))?;
                if spec.take == Take::Put {
                    put_missing(tx, t)?;
                } else {
                    take_in_as(tx, t, spec)?;
                }
            }
            let delivery: Option<(bool, Option<String>)> = tx
                .query_row(
                    "SELECT sent_to_agent, target_session_id FROM thread_summaries
                      WHERE thread_id = ?1",
                    params![tid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((sent, target)) = delivery
                && !held_in(tx, id)?
            {
                tx.execute(
                    "UPDATE threads SET sent_to_agent = ?2, target_session_id = ?3 WHERE id = ?1",
                    params![tid, sent, target],
                )?;
                put_summary_in(tx, tid, None, false)?;
            }
            Ok(())
        })
    }

    /// Step 4 ([module docs](self)), at the instance: thread `tid`'s
    /// summary, if it has one, names its new page with the rewritten
    /// snapshot version, anchor and path, and its addressing versions
    /// renumbered unless the new page's store already told it; a new page
    /// whose threads moved is handed the instance's delivery of it
    /// (`thread.delivery`); the transfer is marked arrived. Once arrived,
    /// a repeat changes nothing.
    ///
    /// # Errors
    /// The database's.
    pub fn thread_arrived(&self, tid: &str) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            let Some(t) = transfer_in(tx, tid)? else {
                return Ok(());
            };
            if t.arrived {
                return Ok(());
            }
            let to = t.to.as_str();
            let r = &t.rewrite;
            let summary: Option<(String, bool, Option<String>)> = tx
                .query_row(
                    "SELECT artifact_id, sent_to_agent, target_session_id FROM thread_summaries
                      WHERE thread_id = ?1",
                    params![tid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((was, sent, target)) = summary {
                tx.execute(
                    "UPDATE thread_summaries SET artifact_id = ?2, version_n = ?3, anchor_json = ?4,
                        live_path = ?5 WHERE thread_id = ?1",
                    params![tid, to, r.version_n, r.anchor_json, r.live_path],
                )?;
                if was != to
                    && let Some(map) = &r.versions
                {
                    let old: Vec<(u32, String, i64)> = tx
                        .prepare(
                            "SELECT version_n, created_at, ord FROM thread_summary_versions
                              WHERE thread_id = ?1",
                        )?
                        .query_map(params![tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    tx.execute(
                        "DELETE FROM thread_summary_versions WHERE thread_id = ?1",
                        params![tid],
                    )?;
                    for (n, at, ord) in old {
                        if let Some((_, m)) = map.iter().find(|(from, _)| *from == n) {
                            tx.execute(
                                "INSERT OR IGNORE INTO thread_summary_versions
                                   (thread_id, version_n, created_at, ord) VALUES (?1, ?2, ?3, ?4)",
                                params![tid, m, at, ord],
                            )?;
                        }
                    }
                }
                if moved_in(tx, to)? {
                    let body = serde_json::json!({
                        "thread_id": tid, "sent_to_agent": sent, "target_session_id": target,
                    });
                    tx.execute(
                        "INSERT INTO threads_inbound (op_id, artifact_id, kind, body_json, created_at)
                         VALUES (?1, ?2, 'thread.delivery', ?3, ?4)",
                        params![clax_core::ids::new_ulid(), to, body.to_string(), now],
                    )?;
                }
            }
            tx.execute(
                "UPDATE thread_transfers SET state = 'arrived' WHERE thread_id = ?1",
                params![tid],
            )?;
            Ok(())
        })
    }

    /// Step 5 ([module docs](self)), at the store the thread left: drops
    /// transfer `transfer_id`'s parcel; one already dropped is left so.
    ///
    /// # Errors
    /// The database's.
    pub fn drop_thread_parcel(&self, transfer_id: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM thread_parcels WHERE transfer_id = ?1",
                params![transfer_id],
            )?;
            Ok(())
        })
    }

    /// Step 5 ([module docs](self)), at the instance: thread `tid`'s
    /// transfer is finished (or its thread was deleted before it was taken
    /// out), and goes.
    ///
    /// # Errors
    /// The database's.
    pub fn thread_transfer_done(&self, tid: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM thread_transfers WHERE thread_id = ?1",
                params![tid],
            )?;
            Ok(())
        })
    }

    /// `step` of a transfer on artifact `aid`'s threads at this store: the
    /// store's side of a host's carry.
    ///
    /// # Errors
    /// As the step's method.
    pub fn carry_step(&self, aid: &ArtifactId, step: &CarryStep) -> Result<Carried> {
        Ok(match step {
            CarryStep::TakeOut {
                transfer_id,
                thread_id,
            } => Carried::Parcel {
                parcel: self
                    .take_thread_out(aid, transfer_id, thread_id)?
                    .map(Box::new),
            },
            CarryStep::TakeIn { parcel } => {
                self.take_thread_in(aid, parcel)?;
                Carried::Done
            }
            CarryStep::DropParcel { transfer_id } => {
                self.drop_thread_parcel(transfer_id)?;
                Carried::Done
            }
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
