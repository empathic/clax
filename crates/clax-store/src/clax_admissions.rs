//! What the instance keeps of the artifacts' sites served by stores of
//! their own.
//!
//! Who was admitted (migration 74): each site code the instance handed to
//! such a store, by its artifact, its holder and the browser session it
//! was bound to (the cookie's SHA-256, never the cookie), with when. The
//! instance re-sends these holders' rows ([`Store::export_holder`]) to that
//! store whenever who may read changes, so a revocation reaches the copy;
//! the rows outlive a restart of the instance.
//!
//! Where its pass over every artifact stands ([`SyncPass`], kept in
//! `install`): the instance sends each artifact's copy at its creation and
//! at each change, and sends the artifacts made before that in passes of
//! bounded batches, resumable after the last artifact sent.
//!
//! Which deleted artifacts' stores are owed their erase
//! (`clax_erase_owed`, migrations 74 and 75): an artifact whose store was
//! sent a copy ([`Store::clax_object_made`], or its site sessions handed,
//! [`Store::clax_sessions_hand`]) owes one from the transaction that
//! deletes it, by triggers on `artifacts`: one marking it deleted
//! (`deleted_at`), or one deleting its row for good while unmarked (a
//! draft deleted or swept), but for a row of no version, whose ID the
//! create that replaces it writes again. It owes it until
//! [`Store::clax_forget`] records it done, which reads no row of the
//! artifact. It outlives a restart of the instance, which erases what is
//! owed from its alarm.

use super::Store;
use crate::site_sessions::Holder;
use clax_core::{ArtifactId, Result};
use rusqlite::{OptionalExtension, params};

/// One admission: a holder let into artifact `artifact_id`'s own site,
/// bound to browser session `browser_session` (when made from one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub artifact_id: String,
    pub holder: Holder,
    pub browser_session: Option<String>,
    pub admitted_at: String,
}

fn admission(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Admission>> {
    let (artifact_id, kind, who, browser, at): (String, String, String, String, String) =
        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
    let who = Some(who).filter(|w| !w.is_empty());
    Ok(Holder::from_parts(&kind, who).map(|holder| Admission {
        artifact_id,
        holder,
        browser_session: Some(browser).filter(|b| !b.is_empty()),
        admitted_at: at,
    }))
}

/// Where the instance's pass over every artifact stands
/// ([`Store::clax_sync_state`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncPass {
    /// The artifact ID the running pass resumes after (`""`: from the
    /// first artifact); `None` when no pass runs.
    pub after: Option<String>,
    /// When a pass first sent every artifact; `None` before one has.
    pub complete_at: Option<String>,
}

/// `install`'s key of the running pass's cursor.
const SYNC_AFTER: &str = "clax_sync_after";
/// `install`'s key of when a pass first sent every artifact.
const SYNC_COMPLETE_AT: &str = "clax_sync_complete_at";
/// `install`'s key, before an artifact's ID, of when its own server was
/// first sent the site sessions this store made for it
/// ([`Store::clax_sessions_handed`]).
const SESSIONS_HANDED: &str = "clax_sessions_handed:";
/// `install`'s key, before an artifact's ID, of when a first copy left for
/// its own server ([`Store::clax_object_made`]). Migration 74's trigger
/// reads it by this spelling.
const OBJECT_MADE: &str = "clax_object:";
/// The wait before an owed erase that failed is tried again
/// ([`Store::clax_erase_failed`]) after its first failure; it doubles after
/// each failure in a row, up to [`ERASE_RETRY_MAX`].
pub const ERASE_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(30);
/// The longest wait before an owed erase that failed is tried again.
pub const ERASE_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(3600);

/// The wait before an owed erase is tried again after `failures` failures
/// in a row (at least 1): [`ERASE_RETRY_BASE`] doubled `failures - 1`
/// times, at most [`ERASE_RETRY_MAX`].
fn erase_retry_in(failures: u32) -> std::time::Duration {
    let doublings = failures.saturating_sub(1).min(16);
    ERASE_RETRY_BASE
        .saturating_mul(1 << doublings)
        .min(ERASE_RETRY_MAX)
}

/// `install`'s key of the instance's copy epoch ([`Store::clax_copy_epoch_next`]).
const COPY_EPOCH: &str = "clax_copy_epoch";
/// `install`'s key, in an artifact's own store, of the sequence of the
/// last copy it took in ([`Store::clax_copy_taken`]).
const COPY_TAKEN: &str = "clax_copy_taken";

const SELECT: &str =
    "SELECT artifact_id, holder_kind, holder, browser_session, admitted_at FROM clax_admissions";

/// The admissions of a person or a guest by public ID
/// ([`Store::clax_admissions_of_person`]).
pub(crate) const ADMISSIONS_OF_PERSON: &str =
    "SELECT artifact_id, holder_kind, holder, browser_session, admitted_at
       FROM clax_admissions WHERE holder = ?1 AND holder_kind IN ('person', 'guest')";

/// The admissions bound to a browser session
/// ([`Store::clax_admissions_of_browser`]).
pub(crate) const ADMISSIONS_OF_BROWSER: &str =
    "SELECT artifact_id, holder_kind, holder, browser_session, admitted_at
       FROM clax_admissions WHERE browser_session = ?1";

/// The artifacts a person made that anyone was admitted to
/// ([`Store::clax_admitted_made_by`]).
pub(crate) const ADMITTED_MADE_BY: &str =
    "SELECT a.id FROM artifacts a INDEXED BY artifacts_by_person
      WHERE a.person = ?1 AND a.deleted_at IS NULL
        AND EXISTS (SELECT 1 FROM clax_admissions c WHERE c.artifact_id = a.id)";

/// A pass's next batch ([`Store::clax_sync_batch`]): by the primary key.
pub(crate) const SYNC_BATCH: &str =
    "SELECT id FROM artifacts WHERE id > ?1 AND deleted_at IS NULL ORDER BY id LIMIT ?2";

/// Sets `install`'s `k` to `v`.
fn put_install(tx: &rusqlite::Transaction<'_>, k: &str, v: &str) -> rusqlite::Result<usize> {
    tx.execute(
        "INSERT INTO install (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v",
        params![k, v],
    )
}

impl Store {
    /// Records that `holder`, bound to `browser_session` (its cookie's
    /// SHA-256) when made from one, was admitted to artifact `aid`'s own
    /// site now; a second admission of the same updates its time.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admit(
        &self,
        aid: &ArtifactId,
        holder: &Holder,
        browser_session: Option<&str>,
    ) -> Result<()> {
        let (kind, who) = holder.parts();
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO clax_admissions
                    (artifact_id, holder_kind, holder, browser_session, admitted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (artifact_id, holder_kind, holder, browser_session)
                 DO UPDATE SET admitted_at = excluded.admitted_at",
                params![
                    aid.as_str(),
                    kind,
                    who.unwrap_or(""),
                    browser_session.unwrap_or(""),
                    now
                ],
            )?;
            Ok(())
        })
    }

    /// The admissions of the artifacts `aids`, or of every artifact with
    /// `None`, by artifact.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admissions(&self, aids: Option<&[String]>) -> Result<Vec<Admission>> {
        self.with_read(|c| {
            let mut out = Vec::new();
            match aids {
                None => {
                    let mut stmt = c.prepare(&format!("{SELECT} ORDER BY artifact_id"))?;
                    for a in stmt.query_map([], admission)? {
                        out.extend(a?);
                    }
                }
                Some(aids) => {
                    let mut stmt = c.prepare_cached(&format!("{SELECT} WHERE artifact_id = ?1"))?;
                    for aid in aids {
                        for a in stmt.query_map(params![aid], admission)? {
                            out.extend(a?);
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    /// The admissions of the person or guest of public ID `pid`
    /// (`clax_admissions_by_holder`).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admissions_of_person(&self, pid: &str) -> Result<Vec<Admission>> {
        self.admissions_where(ADMISSIONS_OF_PERSON, pid)
    }

    /// The admissions bound to the browser session whose cookie's SHA-256
    /// is `sha256` (`clax_admissions_by_browser`).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admissions_of_browser(&self, sha256: &str) -> Result<Vec<Admission>> {
        if sha256.is_empty() {
            return Ok(Vec::new());
        }
        self.admissions_where(ADMISSIONS_OF_BROWSER, sha256)
    }

    fn admissions_where(&self, sql: &str, arg: &str) -> Result<Vec<Admission>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(sql)?;
            let mut out = Vec::new();
            for a in stmt.query_map(params![arg], admission)? {
                out.extend(a?);
            }
            Ok(out)
        })
    }

    /// The artifacts the person of public ID `pid` made that anyone was
    /// admitted to: what others read of them follows the maker
    /// (`crate::reach`).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_admitted_made_by(&self, pid: &str) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(ADMITTED_MADE_BY)?;
            let ids = stmt
                .query_map(params![pid], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Forgets admission `a` (its browser session ended: nothing it let in
    /// can read again).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_forget_admission(&self, a: &Admission) -> Result<()> {
        let (kind, who) = a.holder.parts();
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_admissions WHERE artifact_id = ?1 AND holder_kind = ?2
                    AND holder = ?3 AND browser_session = ?4",
                params![
                    a.artifact_id,
                    kind,
                    who.unwrap_or(""),
                    a.browser_session.as_deref().unwrap_or("")
                ],
            )?;
            Ok(())
        })
    }

    /// Where the pass over every artifact stands: with nothing recorded,
    /// the first pass is due from the first artifact.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sync_state(&self) -> Result<SyncPass> {
        self.with_read(|c| {
            let get = |k: &str| -> Result<Option<String>> {
                Ok(
                    c.query_row("SELECT v FROM install WHERE k = ?1", params![k], |r| {
                        r.get(0)
                    })
                    .optional()?,
                )
            };
            let (after, complete_at) = (get(SYNC_AFTER)?, get(SYNC_COMPLETE_AT)?);
            Ok(SyncPass {
                after: after.or_else(|| complete_at.is_none().then(String::new)),
                complete_at,
            })
        })
    }

    /// The IDs of at most `limit` artifacts not deleted after artifact ID
    /// `after` (`""`: from the first), in ID order: a pass's next batch.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sync_batch(&self, after: &str, limit: usize) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(SYNC_BATCH)?;
            let ids = stmt
                .query_map(params![after, limit as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Records that the running pass sent every artifact up to and
    /// including artifact ID `after`.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sync_advance(&self, after: &str) -> Result<()> {
        self.with_tx(|tx| {
            put_install(tx, SYNC_AFTER, after)?;
            Ok(())
        })
    }

    /// Ends the running pass: it sent every artifact. The first such end is
    /// recorded as when every artifact first had its copy, and kept.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sync_finish(&self) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute("DELETE FROM install WHERE k = ?1", params![SYNC_AFTER])?;
            tx.execute(
                "INSERT OR IGNORE INTO install (k, v) VALUES (?1, ?2)",
                params![SYNC_COMPLETE_AT, now],
            )?;
            Ok(())
        })
    }

    /// Starts another pass from the first artifact (a change may have
    /// been missed), keeping when the first completed.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sync_restart(&self) -> Result<()> {
        self.with_tx(|tx| {
            put_install(tx, SYNC_AFTER, "")?;
            Ok(())
        })
    }

    /// Whether artifact `aid`'s own server was sent the site sessions this
    /// store made for it ([`Store::export_site_sessions`]): they are sent
    /// once, with its first copy, and live there alone after.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sessions_handed(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM install WHERE k = ?1)",
                params![format!("{SESSIONS_HANDED}{}", aid.as_str())],
                |r| r.get(0),
            )?)
        })
    }

    /// Records that artifact `aid`'s own server took the site sessions this
    /// store made for it, now; a second record keeps the first's time.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_sessions_hand(&self, aid: &ArtifactId) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO install (k, v) VALUES (?1, ?2)",
                params![format!("{SESSIONS_HANDED}{}", aid.as_str()), now],
            )?;
            Ok(())
        })
    }

    /// The instance's next copy epoch, recorded: one more than the last
    /// (the first is 1). Each start of the instance takes one, and numbers
    /// its copies after it, so a copy's sequence never repeats and grows
    /// across restarts.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_copy_epoch_next(&self) -> Result<u64> {
        self.with_tx(|tx| {
            let n: i64 = tx.query_row(
                "INSERT INTO install (k, v) VALUES (?1, '1')
                 ON CONFLICT (k) DO UPDATE SET v = CAST(v AS INTEGER) + 1
                 RETURNING CAST(v AS INTEGER)",
                params![COPY_EPOCH],
                |r| r.get(0),
            )?;
            Ok(n as u64)
        })
    }

    /// The instance's next copy epoch past `epoch`, recorded: one more
    /// than the greater of `epoch` and the last ([`Store::clax_copy_epoch_next`]),
    /// for a sequence that fell behind a server's.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_copy_epoch_past(&self, epoch: u64) -> Result<u64> {
        let floor = epoch as i64;
        self.with_tx(|tx| {
            let n: i64 = tx.query_row(
                "INSERT INTO install (k, v) VALUES (?1, CAST(?2 + 1 AS TEXT))
                 ON CONFLICT (k) DO UPDATE SET v = MAX(CAST(v AS INTEGER), ?2) + 1
                 RETURNING CAST(v AS INTEGER)",
                params![COPY_EPOCH, floor],
                |r| r.get(0),
            )?;
            Ok(n as u64)
        })
    }

    /// In an artifact's own store: the sequence of the last copy it took
    /// in (0 before any).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_copy_taken(&self) -> Result<u64> {
        self.with_read(|c| {
            let v: Option<String> = c
                .query_row(
                    "SELECT v FROM install WHERE k = ?1",
                    params![COPY_TAKEN],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(v.and_then(|v| v.parse().ok()).unwrap_or(0))
        })
    }

    /// In an artifact's own store: records `seq` as the last copy it took
    /// in.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_copy_take(&self, seq: u64) -> Result<()> {
        self.with_tx(|tx| {
            put_install(tx, COPY_TAKEN, &seq.to_string())?;
            Ok(())
        })
    }

    /// Records that a copy is about to leave for artifact `aid`'s own
    /// store (its first, until its site sessions were handed): from now
    /// on its deletion owes that store its erase
    /// ([`Store::clax_erases_owed`]). A second record keeps the first's
    /// time.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_object_made(&self, aid: &ArtifactId) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO install (k, v) VALUES (?1, ?2)",
                params![format!("{OBJECT_MADE}{}", aid.as_str()), now],
            )?;
            Ok(())
        })
    }

    /// At most `limit` deleted artifacts whose own store is owed its erase
    /// (see the module docs) and due to be tried now by the store's clock
    /// ([`Store::clax_erase_failed`]): soonest first, then in ID order.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_erases_owed(&self, limit: usize) -> Result<Vec<String>> {
        let now = self.now();
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT artifact_id FROM clax_erase_owed WHERE next_try <= ?1
                  ORDER BY next_try, artifact_id LIMIT ?2",
            )?;
            let ids = stmt
                .query_map(params![now, limit as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Records that artifact `aid`'s owed erase failed now: it is not due
    /// again before a wait of [`ERASE_RETRY_BASE`], doubled after each
    /// failure in a row, at most [`ERASE_RETRY_MAX`]. Whether an erase of
    /// `aid` is owed.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_erase_failed(&self, aid: &str) -> Result<bool> {
        let now = self.now_utc();
        self.with_tx(|tx| {
            let failures: Option<u32> = tx
                .query_row(
                    "SELECT attempts FROM clax_erase_owed WHERE artifact_id = ?1",
                    params![aid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(failures) = failures.map(|n| n.saturating_add(1)) else {
                return Ok(false);
            };
            let wait = chrono::Duration::from_std(erase_retry_in(failures))
                .unwrap_or(chrono::Duration::MAX);
            let next = clax_core::time::stamp(now.checked_add_signed(wait).unwrap_or(now));
            tx.execute(
                "UPDATE clax_erase_owed SET attempts = ?2, next_try = ?3 WHERE artifact_id = ?1",
                params![aid, failures, next],
            )?;
            Ok(true)
        })
    }

    /// When the next owed erase is due ([`Store::clax_erases_owed`]): now,
    /// by the store's clock, when one is due already; `None` when none is
    /// owed.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_erase_next_try(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
        let read = || {
            self.with_read(|c| {
                Ok(
                    c.query_row("SELECT MIN(next_try) FROM clax_erase_owed", [], |r| {
                        r.get(0)
                    })?,
                )
            })
        };
        let first = self.due.get(&self.due.erases, |_| true, read)?;
        let now = self.now_utc();
        Ok(first.map(|t| {
            chrono::DateTime::parse_from_rfc3339(&t)
                .map(|t| t.to_utc())
                .unwrap_or(now)
                .max(now)
        }))
    }

    /// Forgets every admission of artifact `aid`, its owed erase and that
    /// its own store was sent a copy (it was deleted, and that store
    /// erased).
    ///
    /// # Errors
    /// The database's.
    pub fn clax_forget(&self, aid: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_admissions WHERE artifact_id = ?1",
                params![aid],
            )?;
            tx.execute(
                "DELETE FROM clax_erase_owed WHERE artifact_id = ?1",
                params![aid],
            )?;
            tx.execute(
                "DELETE FROM install WHERE k IN (?1, ?2)",
                params![
                    format!("{OBJECT_MADE}{aid}"),
                    format!("{SESSIONS_HANDED}{aid}")
                ],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::{artifact, store};

    #[test]
    fn an_admission_is_kept_once_per_holder_and_browser_and_forgotten() {
        let (_d, st) = store();
        let a = artifact(&st, None);
        let b = artifact(&st, None);
        let sam = Holder::Person("u_sam".into());
        st.clax_admit(&a, &sam, Some("sha-1")).unwrap();
        st.clax_admit(&a, &sam, Some("sha-1")).unwrap();
        st.clax_admit(&a, &Holder::Link, None).unwrap();
        st.clax_admit(&b, &Holder::Owner, None).unwrap();
        let of_a = st.clax_admissions(Some(&[a.as_str().to_string()])).unwrap();
        assert_eq!(of_a.len(), 2, "{of_a:?}");
        assert!(
            of_a.iter()
                .any(|x| x.holder == Holder::Link && x.browser_session.is_none())
        );
        assert!(
            of_a.iter()
                .any(|x| x.holder == sam && x.browser_session.as_deref() == Some("sha-1"))
        );
        assert_eq!(st.clax_admissions(None).unwrap().len(), 3);
        let sams = of_a.iter().find(|x| x.holder == sam).unwrap();
        st.clax_forget_admission(sams).unwrap();
        assert_eq!(
            st.clax_admissions(Some(&[a.as_str().to_string()]))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            st.clax_admissions_of_browser("sha-1").unwrap().len(),
            0,
            "forgotten"
        );
        st.clax_admit(&b, &sam, Some("sha-2")).unwrap();
        st.clax_admit(&a, &Holder::Guest("u_sam".into()), None)
            .unwrap();
        let of_sam = st.clax_admissions_of_person("u_sam").unwrap();
        assert_eq!(of_sam.len(), 2, "as a person and as a guest: {of_sam:?}");
        let of_browser = st.clax_admissions_of_browser("sha-2").unwrap();
        assert_eq!(of_browser.len(), 1);
        assert_eq!(of_browser[0].artifact_id, b.as_str());
        assert!(st.clax_admissions_of_browser("").unwrap().is_empty());
        st.clax_forget(a.as_str()).unwrap();
        assert_eq!(st.clax_admissions(None).unwrap().len(), 2, "b's stay");
    }

    #[test]
    fn copy_epochs_grow_and_the_last_copy_taken_is_kept() {
        let (_d, st) = store();
        assert_eq!(st.clax_copy_epoch_next().unwrap(), 1);
        assert_eq!(st.clax_copy_epoch_next().unwrap(), 2);
        assert_eq!(st.clax_copy_taken().unwrap(), 0);
        st.clax_copy_take(7).unwrap();
        assert_eq!(st.clax_copy_taken().unwrap(), 7);
        assert_eq!(
            st.clax_copy_epoch_past(9).unwrap(),
            10,
            "past a greater one"
        );
        assert_eq!(st.clax_copy_epoch_past(4).unwrap(), 11, "never back");
        assert_eq!(st.clax_copy_epoch_next().unwrap(), 12);
    }

    #[test]
    fn a_deleted_artifact_whose_store_took_a_copy_owes_its_erase_until_forgotten() {
        let (_d, st) = store();
        let ctx = clax_core::audit::AuditCtx::DAEMON;
        let copied = artifact(&st, None);
        let handed = artifact(&st, None);
        let never = artifact(&st, None);
        st.clax_object_made(&copied).unwrap();
        st.clax_object_made(&copied).unwrap();
        st.clax_sessions_hand(&handed).unwrap();
        assert!(st.clax_erases_owed(10).unwrap().is_empty(), "none deleted");
        for a in [&copied, &handed, &never] {
            st.delete_artifact(&ctx, a).unwrap();
        }
        let mut want = vec![copied.as_str().to_string(), handed.as_str().to_string()];
        want.sort();
        assert_eq!(
            st.clax_erases_owed(10).unwrap(),
            want,
            "the two whose store took a copy, in the deletion's own transaction"
        );
        assert_eq!(st.clax_erases_owed(1).unwrap(), want[..1]);
        st.clax_forget(copied.as_str()).unwrap();
        assert_eq!(st.clax_erases_owed(10).unwrap(), [handed.as_str()]);
        assert!(
            !st.clax_sessions_handed(&copied).unwrap(),
            "nothing of it is kept"
        );
        st.clax_forget(handed.as_str()).unwrap();
        assert!(st.clax_erases_owed(10).unwrap().is_empty());
    }

    /// An owed erase that failed is not due again before its wait, 30 s
    /// after the first failure, doubled after each failure in a row, at
    /// most an hour; the others owed stay due meanwhile.
    #[test]
    fn a_failed_erase_waits_twice_as_long_after_each_failure_up_to_an_hour() {
        use clax_core::working::ManualClock;
        let c = std::sync::Arc::new(ManualClock::at("2026-10-16T10:00:00Z"));
        let (_d, st) = crate::test_util::store_with_clock(c.clone());
        let ctx = clax_core::audit::AuditCtx::DAEMON;
        let a = artifact(&st, None);
        let b = artifact(&st, None);
        assert_eq!(st.clax_erase_next_try().unwrap(), None, "none owed");
        for x in [&a, &b] {
            st.clax_object_made(x).unwrap();
            st.delete_artifact(&ctx, x).unwrap();
        }
        let t0 = st.now_utc();
        assert_eq!(st.clax_erase_next_try().unwrap(), Some(t0), "due now");
        assert!(st.clax_erase_failed(a.as_str()).unwrap());
        assert_eq!(
            st.clax_erases_owed(10).unwrap(),
            [b.as_str()],
            "b alone is due"
        );
        assert_eq!(st.clax_erase_next_try().unwrap(), Some(t0));
        st.clax_forget(b.as_str()).unwrap();
        let mut wait = 30;
        for _ in 0..10 {
            assert_eq!(
                st.clax_erase_next_try().unwrap(),
                Some(st.now_utc() + chrono::Duration::seconds(wait))
            );
            c.advance(wait - 1);
            assert!(st.clax_erases_owed(10).unwrap().is_empty(), "not yet");
            c.advance(1);
            assert_eq!(st.clax_erases_owed(10).unwrap(), [a.as_str()]);
            assert!(st.clax_erase_failed(a.as_str()).unwrap());
            wait = (wait * 2).min(3600);
        }
        assert_eq!(wait, 3600, "capped");
        assert!(
            !st.clax_erase_failed(b.as_str()).unwrap(),
            "b is owed nothing"
        );
        st.clax_forget(a.as_str()).unwrap();
        assert_eq!(st.clax_erase_next_try().unwrap(), None);
    }

    #[test]
    fn a_pass_over_every_artifact_resumes_after_its_cursor_and_is_recorded_once_done() {
        let (_d, st) = store();
        let mut made: Vec<String> = (0..5)
            .map(|_| artifact(&st, None).as_str().to_string())
            .collect();
        made.sort();
        // No pass recorded: the first is due, from the first artifact.
        assert_eq!(
            st.clax_sync_state().unwrap(),
            SyncPass {
                after: Some(String::new()),
                complete_at: None
            }
        );
        let first = st.clax_sync_batch("", 2).unwrap();
        assert_eq!(first, made[..2]);
        st.clax_sync_advance(&first[1]).unwrap();
        // A restart reads where it stopped.
        let at = st.clax_sync_state().unwrap().after.unwrap();
        assert_eq!(at, made[1]);
        assert_eq!(st.clax_sync_batch(&at, 10).unwrap(), made[2..]);
        st.clax_sync_finish().unwrap();
        let done = st.clax_sync_state().unwrap();
        assert_eq!(done.after, None, "no pass runs");
        let when = done.complete_at.expect("recorded");
        // Another pass (a receiver that fell behind) keeps the first record.
        st.clax_sync_restart().unwrap();
        assert_eq!(
            st.clax_sync_state().unwrap(),
            SyncPass {
                after: Some(String::new()),
                complete_at: Some(when.clone())
            }
        );
        st.clax_sync_finish().unwrap();
        assert_eq!(st.clax_sync_state().unwrap().complete_at, Some(when));
    }
}
