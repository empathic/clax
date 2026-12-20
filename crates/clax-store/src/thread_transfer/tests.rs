use super::*;
use crate::site::{KIND_MOVE, MoveBy, Refile};
use crate::test_util::{DAEMON, anchor, store};
use crate::thread_rows::{MoveState, THREAD_TABLES};
use crate::threads::{AUTHOR_VIEWER, NewComment, NewThread};
use clax_core::live::PageKey;
use clax_core::model::Thread;

const ORIGIN: &str = "http://localhost:5173";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-png-body";

/// An instance with two live pages, `/a` (with a thread, a reply and a
/// look) and `/b`, and a store of each page's own, holding its site copy.
struct World {
    _dirs: Vec<tempfile::TempDir>,
    i: Store,
    ca: Store,
    cb: Store,
    a: ArtifactId,
    b: ArtifactId,
    tid: String,
}

fn page(st: &Store, path: &str) -> ArtifactId {
    let key = PageKey {
        origin: ORIGIN.into(),
        path: path.into(),
    };
    let e = st
        .ensure_live_page(DAEMON, &key, path, Some(format!("<p>{path}").as_bytes()))
        .unwrap();
    ArtifactId::parse(&e.artifact.id).unwrap()
}

fn comment(body: &str) -> NewComment {
    NewComment {
        author_kind: AUTHOR_VIEWER,
        author_name: "Sam".into(),
        author_public_id: None,
        via_session_id: None,
        body: body.into(),
        via_page: false,
    }
}

/// Moves page `aid`'s threads from the instance `i` to its own store `c`,
/// every step of the move.
fn move_page(i: &Store, c: &Store, aid: &ArtifactId) {
    i.begin_threads_move_for_test(aid).unwrap();
    let rows = i.export_threads(aid).unwrap();
    c.import_threads(aid, &rows).unwrap();
    i.forget_threads(aid).unwrap();
}

/// A [`World`] whose page `/a`'s threads moved to its own store when
/// `a_moved`, and `/b`'s when `b_moved`.
fn world(a_moved: bool, b_moved: bool) -> World {
    let (d1, i) = store();
    let (d2, ca) = store();
    let (d3, cb) = store();
    let a = page(&i, "/a");
    let b = page(&i, "/b");
    let version_n = i.get_artifact(&a).unwrap().unwrap().current_version;
    let t = i
        .create_thread(
            DAEMON,
            &a,
            NewThread {
                version_n,
                anchor: anchor(),
                author_name: "Ana".into(),
                author_public_id: None,
                body: "Fix this".into(),
                clip: Some(PNG.to_vec()),
                via_page: false,
            },
        )
        .unwrap();
    i.add_comment(DAEMON, &t.id, comment("and this")).unwrap();
    let sam = i
        .upsert_viewer("01ARZ3NDEKTSV4RRFFQ69G5FAV", Some("Sam"))
        .unwrap();
    i.mark_looked(&sam.id, &a, std::slice::from_ref(&t.id))
        .unwrap();
    ca.import_clax(&i.export_clax(&a).unwrap()).unwrap();
    cb.import_clax(&i.export_clax(&b).unwrap()).unwrap();
    if a_moved {
        move_page(&i, &ca, &a);
    }
    if b_moved {
        move_page(&i, &cb, &b);
    }
    World {
        _dirs: vec![d1, d2, d3],
        i,
        ca,
        cb,
        a,
        b,
        tid: t.id,
    }
}

impl World {
    /// The store that holds page `aid`'s threads.
    fn holder(&self, aid: &ArtifactId) -> &Store {
        let moved = self.i.threads_move_state(aid).unwrap() == Some(MoveState::Moved);
        match (moved, aid == &self.a) {
            (false, _) => &self.i,
            (true, true) => &self.ca,
            (true, false) => &self.cb,
        }
    }

    /// Re-files the thread onto `/b` at the instance.
    fn refile(&self) -> Result<crate::site::Refiled> {
        self.i.refile_threads(
            DAEMON,
            &[(
                self.b.to_string(),
                Refile {
                    thread_id: self.tid.clone(),
                    live_path: None,
                    route: None,
                },
            )],
            &MoveBy {
                by: "viewer:u_x".into(),
                kind: KIND_MOVE,
                rule_id: None,
            },
            &[],
        )
    }

    /// Both ways between the instance and page `aid`'s own store, when its
    /// threads moved: what the instance queued for it, then its outbox.
    fn settle(&self, aid: &ArtifactId) {
        let c = self.holder(aid);
        if std::ptr::eq(c, &self.i) {
            return;
        }
        let inbound = self.i.threads_inbound(aid, 100).unwrap();
        if let Some(last) = inbound.last().map(|o| o.seq) {
            c.apply_thread_ops(aid, &inbound).unwrap();
            self.i.threads_inbound_taken(aid, last).unwrap();
        }
        let ops = c.clax_outbox(aid, 100).unwrap();
        if let Some(last) = ops.last().map(|o| o.seq) {
            self.i.apply_clax_ops(aid, &ops).unwrap();
            c.clax_outbox_taken(aid, last).unwrap();
        }
    }

    /// Carries the thread's transfer as the host does
    /// (`clax_http::thread_host::MovingThreads::carry`), stopping after
    /// `stop`; `false` when it stopped there.
    fn carry_until(&self, stop: Step) -> bool {
        let Some(t) = self.i.thread_transfer(&self.tid).unwrap() else {
            return true;
        };
        let (from, to) = (self.holder(&t.from), self.holder(&t.to));
        let from_there = !std::ptr::eq(from, &self.i);
        if !t.arrived {
            let kept = self.i.thread_parcel(&t.transfer_id).unwrap();
            let parcel = match kept {
                Some(p) => Some(p),
                None => {
                    self.settle(&t.from);
                    from.take_thread_out(&t.from, &t.transfer_id, &t.thread_id)
                        .unwrap()
                }
            };
            if stop == Step::TakeOut {
                return false;
            }
            let Some(mut parcel) = parcel else {
                self.i.thread_transfer_done(&t.thread_id).unwrap();
                return true;
            };
            self.settle(&t.from);
            t.rewrite.apply(&mut parcel).unwrap();
            to.take_thread_in(&t.to, &parcel).unwrap();
            if stop == Step::TakeIn {
                return false;
            }
            self.i.thread_arrived(&t.thread_id).unwrap();
            if stop == Step::Arrived {
                return false;
            }
        }
        self.settle(&t.to);
        self.i.drop_thread_parcel(&t.transfer_id).unwrap();
        if from_there {
            from.drop_thread_parcel(&t.transfer_id).unwrap();
        }
        if stop == Step::Drop {
            return false;
        }
        self.i.thread_transfer_done(&t.thread_id).unwrap();
        true
    }

    /// How many rows of the thread `st` holds, by [`THREAD_ONE`], the
    /// `viewers` rows aside.
    fn rows(&self, st: &Store) -> usize {
        st.with_read(|c| {
            THREAD_ONE
                .iter()
                .filter(|t| t.name != "viewers")
                .map(|t| Ok(select(c, t, Some(&self.tid), &[&self.tid])?.rows.len()))
                .sum::<Result<usize>>()
        })
        .unwrap()
    }

    fn count(&self, st: &Store, sql: &str) -> i64 {
        st.with_read(|c| Ok(c.query_row(sql, params![self.tid], |r| r.get(0))?))
            .unwrap()
    }

    /// The thread where `/b`'s threads are, and every check that it crossed
    /// once: its rows there alone, on `/b`, with `comments` comments and one
    /// move; no parcel or transfer left; the instance's summary of it on
    /// `/b` when `/b`'s threads moved, else none; its clip on `/b`.
    fn crossed_once(&self, comments: usize) -> Thread {
        let at = self.holder(&self.b);
        let t = at.get_thread(&self.tid).unwrap().expect("on /b's store");
        assert_eq!(t.artifact_id, self.b.as_str());
        assert_eq!(t.comments.len(), comments, "no comment lost or doubled");
        for st in [&self.i, &self.ca, &self.cb] {
            if !std::ptr::eq(st, at) {
                assert_eq!(self.rows(st), 0, "no row left behind");
            }
            assert_eq!(
                self.count(
                    st,
                    "SELECT COUNT(*) FROM thread_parcels WHERE thread_id = ?1"
                ),
                0
            );
        }
        assert_eq!(
            self.count(at, "SELECT COUNT(*) FROM thread_moves WHERE thread_id = ?1"),
            1
        );
        assert_eq!(self.i.thread_transfer(&self.tid).unwrap(), None);
        let summaries = self.count(
            &self.i,
            "SELECT COUNT(*) FROM thread_summaries WHERE thread_id = ?1",
        );
        let b_moved = !std::ptr::eq(at, &self.i);
        assert_eq!(summaries, i64::from(b_moved));
        let facts = self.i.facts_thread(&self.tid).unwrap().unwrap();
        assert_eq!(facts.artifact_id, self.b.as_str());
        assert_eq!(facts.version_n, t.version_n);
        assert_eq!(facts.comments.len(), comments);
        assert!(
            self.i.get_version(&self.b, t.version_n).unwrap().is_some(),
            "its snapshot is a version of /b"
        );
        assert_eq!(
            crate::test_util::content_clip(&self.i, &self.b, &self.tid).unwrap(),
            PNG
        );
        t
    }
}

/// The steps of a carry, in order (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    TakeOut,
    TakeIn,
    Arrived,
    Drop,
    Done,
}

#[test]
fn thread_one_lists_the_thread_tables() {
    let one: Vec<&str> = THREAD_ONE.iter().map(|t| t.name).collect();
    let all: Vec<&str> = THREAD_TABLES.iter().map(|t| t.name).collect();
    assert_eq!(one, all);
}

#[test]
fn a_refiling_between_the_instances_pages_rewrites_in_place() {
    let w = world(false, false);
    let done = w.refile().unwrap();
    assert_eq!(done.moved.len(), 1);
    assert_eq!(w.i.thread_transfers_due(10).unwrap(), Vec::<String>::new());
    w.crossed_once(2);
}

#[test]
fn a_thread_crosses_once_in_each_case() {
    for (a_moved, b_moved) in [(false, true), (true, false), (true, true)] {
        let w = world(a_moved, b_moved);
        assert_eq!(w.i.merge_candidates_count(&w.a), 1, "{a_moved} {b_moved}");
        let done = w.refile().unwrap();
        assert_eq!(done.moved.len(), 1);
        assert_eq!(
            w.i.thread_transfers_due(10).unwrap(),
            vec![w.tid.clone()],
            "{a_moved} {b_moved}"
        );
        // Re-filed already: no re-filing takes it again until it crossed.
        assert!(matches!(w.refile(), Err(CoreError::Conflict { .. })));
        assert_eq!(
            w.i.threads_due(None, false, 10).unwrap().transfers,
            vec![w.tid.clone()]
        );
        assert!(w.carry_until(Step::Done));
        let t = w.crossed_once(2);
        // Its own store writes it on /b, and the instance hears of it.
        w.holder(&w.b)
            .add_comment(DAEMON, &t.id, comment("after"))
            .unwrap();
        w.settle(&w.b);
        assert_eq!(
            w.i.facts_thread(&w.tid).unwrap().unwrap().comments.len(),
            3,
            "{a_moved} {b_moved}"
        );
    }
}

#[test]
fn a_stop_at_any_step_resumes_and_the_thread_crosses_once() {
    for (a_moved, b_moved) in [(false, true), (true, false), (true, true)] {
        for stop in [Step::TakeOut, Step::TakeIn, Step::Arrived, Step::Drop] {
            let w = world(a_moved, b_moved);
            w.refile().unwrap();
            // Written before the rows are taken out: it crosses with them.
            w.holder(&w.a)
                .add_comment(DAEMON, &w.tid, comment("before"))
                .unwrap();
            assert!(!w.carry_until(stop), "{stop:?}");
            if stop == Step::TakeOut {
                // Written once they are out: no thread to write, so
                // nothing is lost.
                assert!(
                    w.holder(&w.a)
                        .add_comment(DAEMON, &w.tid, comment("lost"))
                        .is_err()
                );
            }
            // The step again, then the rest, then once more: as once.
            w.carry_until(stop);
            assert!(w.carry_until(Step::Done));
            assert!(w.carry_until(Step::Done));
            w.crossed_once(3);
        }
    }
}

#[test]
fn a_thread_deleted_before_it_is_taken_out_crosses_nothing() {
    let w = world(true, true);
    w.refile().unwrap();
    w.ca.delete_thread(DAEMON, &w.tid).unwrap();
    w.settle(&w.a);
    assert!(w.carry_until(Step::Done));
    assert_eq!(w.i.thread_transfer(&w.tid).unwrap(), None);
    for st in [&w.i, &w.ca, &w.cb] {
        assert_eq!(w.rows(st), 0);
    }
}

#[test]
fn a_store_takes_in_only_its_own_artifacts_thread() {
    let w = world(true, true);
    w.refile().unwrap();
    let t = w.i.thread_transfer(&w.tid).unwrap().unwrap();
    let parcel =
        w.ca.take_thread_out(&w.a, &t.transfer_id, &w.tid)
            .unwrap()
            .unwrap();
    // Not made /b's yet: /b's store refuses rows of /a's thread.
    assert!(w.cb.take_thread_in(&w.b, &parcel).is_err());
    let mut other = parcel.clone();
    t.rewrite.apply(&mut other).unwrap();
    other.artifact_id = w.a.to_string();
    assert!(w.cb.take_thread_in(&w.b, &other).is_err());
}

impl Store {
    /// How many threads of page `aid` a merge rule could take, held or
    /// summarised ([`crate::site::REFILE_CANDIDATES`]).
    fn merge_candidates_count(&self, aid: &ArtifactId) -> usize {
        self.with_read(|c| {
            crate::site::candidates(
                c,
                crate::site::REFILE_CANDIDATES,
                &serde_json::to_string(&[aid.as_str()]).unwrap(),
            )
        })
        .unwrap()
        .len()
    }
}
