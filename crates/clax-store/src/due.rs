//! The due times a host with one connection asks for after everything it
//! does (a Durable Object, which sets its alarm by them), kept from one
//! commit to the next ([`DueTimes`]).
//!
//! Each is a query over rows of this database alone:
//! [`Store::grants_next_due`], [`Store::next_lease_lapse`],
//! [`Store::sessions_next_idle`] and [`Store::clax_erase_next_try`]. On one
//! connection ([`Store::open_on`]) nothing else writes the database, so
//! what one answered stays the answer until the connection commits: a
//! commit hook counts the commits, and an answer read before the last one
//! is read again. Any commit counts, whatever it wrote: no writer has to
//! know which of its rows can move a due time.
//!
//! A pool's store ([`Store::open`]) keeps nothing: other connections and
//! other processes write its database.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use clax_core::Result;
use rusqlite::Connection;

#[cfg(doc)]
use super::Store;

/// One due time's last answer, as the query gave it.
#[derive(Clone)]
struct Answer<T> {
    /// The commits counted before it was read.
    commits: u64,
    value: T,
}

/// One due time, kept.
pub(crate) struct Kept<T>(Mutex<Option<Answer<T>>>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept(Mutex::new(None))
    }
}

/// The due times kept (see the module docs).
#[derive(Default)]
pub(crate) struct DueTimes {
    /// The commits of the one connection; not counted on a pool.
    commits: Arc<AtomicU64>,
    /// Whether the store runs on one connection.
    single: bool,
    /// [`Store::grants_next_due`]'s.
    pub(crate) grants: Kept<Option<i64>>,
    /// [`Store::next_lease_lapse`]'s, with the time it was read at: only a
    /// lease that has not run out by then is in it.
    pub(crate) leases: Kept<(String, Option<String>)>,
    /// [`Store::sessions_next_idle`]'s, with the idle seconds asked for.
    pub(crate) idle: Kept<(i64, Option<i64>)>,
    /// [`Store::clax_erase_next_try`]'s.
    pub(crate) erases: Kept<Option<String>>,
}

impl DueTimes {
    /// Counts `conn`'s commits from now on: the one connection of a store
    /// that has no other.
    pub(crate) fn on_one(conn: &Connection) -> Result<DueTimes> {
        let commits = Arc::new(AtomicU64::new(0));
        let count = commits.clone();
        conn.commit_hook(Some(move || {
            count.fetch_add(1, Ordering::SeqCst);
            false
        }))?;
        Ok(DueTimes {
            commits,
            single: true,
            ..DueTimes::default()
        })
    }

    /// What `kept` holds when it was read after the last commit and
    /// `still` holds of it; else what `read` answers now, which it then
    /// keeps. A failed read keeps nothing.
    pub(crate) fn get<T: Clone>(
        &self,
        kept: &Kept<T>,
        still: impl FnOnce(&T) -> bool,
        read: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        if !self.single {
            return read();
        }
        // Before the read: a commit during it leaves the answer out of date.
        let commits = self.commits.load(Ordering::SeqCst);
        let held = kept
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(a) = held.filter(|a| a.commits == commits && still(&a.value)) {
            return Ok(a.value);
        }
        let value = read()?;
        *kept.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Answer {
            commits,
            value: value.clone(),
        });
        Ok(value)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use crate::people::tests::{approved, pending};
    use crate::test_util::{DAEMON, pool_store, single_store_with_clock};
    use crate::{RegisterSession, Store};
    use chrono::{DateTime, Utc};
    use clax_core::working::ManualClock;
    use std::sync::Arc;
    use std::time::Duration;

    const IDLE: Duration = Duration::from_secs(Store::REMOTE_SESSION_IDLE_SECS);

    fn store() -> (tempfile::TempDir, Arc<ManualClock>, Store) {
        let clock = Arc::new(ManualClock::at("2026-10-16T10:00:00Z"));
        let (dir, st) = single_store_with_clock(clock.clone());
        (dir, clock, st)
    }

    /// The four due times, as a host asks for them after each event.
    fn all(st: &Store) -> [Option<DateTime<Utc>>; 4] {
        [
            st.grants_next_due().unwrap(),
            st.next_lease_lapse().unwrap(),
            st.sessions_next_idle(IDLE).unwrap(),
            st.clax_erase_next_try().unwrap(),
        ]
    }

    /// The jobs `f` runs on the store's connection.
    fn jobs(st: &Store, f: impl FnOnce()) -> u64 {
        let before = st.jobs_run();
        f();
        st.jobs_run() - before
    }

    /// A lease of a thread that need not exist, lapsing at `at`.
    fn lease(st: &Store, thread: &str, at: DateTime<Utc>) {
        st.with_write(|c| {
            c.execute_batch("PRAGMA foreign_keys=OFF")?;
            c.execute(
                "INSERT INTO queue_claims (thread_id, session_id, queue_id, lease_id, fence, expires_at)
                 VALUES (?1, 's', 'q', 'l', 1, ?2)",
                rusqlite::params![thread, clax_core::time::stamp(at)],
            )?;
            c.execute_batch("PRAGMA foreign_keys=ON")?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn asked_again_with_nothing_written_each_query_ran_once() {
        let (_d, clock, st) = store();
        approved(&st, "Sam", [1; 32]);
        let first = all(&st);
        assert!(first[0].is_some());
        assert_eq!(
            jobs(&st, || {
                for _ in 0..50 {
                    // Time passing is no write, nor is a read.
                    clock.advance(1);
                    st.list_grants().unwrap();
                    assert_eq!(all(&st), first);
                }
            }),
            50,
            "the fifty reads alone"
        );
    }

    #[test]
    fn a_write_after_a_read_moves_each_due_time_at_once() {
        let (_d, _c, st) = store();
        let t0 = st.now_utc();
        assert_eq!(all(&st), [None; 4]);

        approved(&st, "Sam", [1; 32]);
        let idle_grant = st.grants_next_due().unwrap();
        assert!(idle_grant.is_some(), "an approved grant goes idle");
        pending(&st, [2; 32]);
        assert!(
            st.grants_next_due().unwrap() < idle_grant,
            "a request lapses sooner"
        );

        lease(&st, "t1", t0 + chrono::Duration::seconds(90));
        assert_eq!(
            st.next_lease_lapse().unwrap(),
            Some(t0 + chrono::Duration::seconds(90))
        );
        lease(&st, "t2", t0 + chrono::Duration::seconds(30));
        assert_eq!(
            st.next_lease_lapse().unwrap(),
            Some(t0 + chrono::Duration::seconds(30))
        );

        let reg = RegisterSession {
            harness: "claude".into(),
            cwd: "/w".into(),
            ..Default::default()
        };
        st.register_session(DAEMON, reg).unwrap();
        assert!(st.sessions_next_idle(IDLE).unwrap().is_some());

        st.with_write(|c| {
            c.execute("INSERT INTO clax_erase_owed (artifact_id) VALUES ('a')", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(st.clax_erase_next_try().unwrap(), Some(t0), "due now");
    }

    #[test]
    fn a_write_rolled_back_changes_nothing_and_a_failed_read_is_not_kept() {
        let (_d, _c, st) = store();
        approved(&st, "Sam", [1; 32]);
        let first = all(&st);
        let undone: clax_core::Result<()> = st.with_tx(|tx| {
            tx.execute("DELETE FROM grants", [])?;
            Err(clax_core::CoreError::NotFound)
        });
        assert!(undone.is_err());
        assert_eq!(all(&st), first);

        st.with_write(|c| Ok(c.execute_batch("ALTER TABLE queue_claims RENAME TO gone")?))
            .unwrap();
        assert!(st.next_lease_lapse().is_err());
        assert!(st.next_lease_lapse().is_err(), "asked again");
    }

    #[test]
    fn a_lease_that_ran_out_with_nothing_written_gives_way_to_the_next() {
        let (_d, clock, st) = store();
        let at = |s| Some(st.now_utc() + chrono::Duration::seconds(s));
        let (soon, later) = (at(30), at(90));
        lease(&st, "t1", soon.unwrap());
        lease(&st, "t2", later.unwrap());
        assert_eq!(st.next_lease_lapse().unwrap(), soon);
        clock.advance(29);
        assert_eq!(st.next_lease_lapse().unwrap(), soon);
        clock.advance(1);
        assert_eq!(st.next_lease_lapse().unwrap(), later);
        clock.advance(60);
        assert_eq!(st.next_lease_lapse().unwrap(), None);
    }

    #[test]
    fn the_idle_time_asked_for_is_the_one_answered() {
        let (_d, _c, st) = store();
        let reg = RegisterSession {
            harness: "claude".into(),
            cwd: "/w".into(),
            ..Default::default()
        };
        st.register_session(DAEMON, reg).unwrap();
        let of = |s| {
            st.sessions_next_idle(Duration::from_secs(s))
                .unwrap()
                .unwrap()
        };
        assert_eq!(of(100) - of(10), chrono::Duration::seconds(90));
    }

    /// Other connections write a pool's database.
    #[test]
    fn a_pool_keeps_nothing() {
        let (_d, st) = pool_store();
        assert_eq!(st.grants_next_due().unwrap(), None);
        let other = rusqlite::Connection::open(st.home().db_path()).unwrap();
        other
            .execute("INSERT INTO clax_erase_owed (artifact_id) VALUES ('a')", [])
            .unwrap();
        assert!(st.clax_erase_next_try().unwrap().is_some());
    }
}
