use super::*;
use crate::test_util::{DAEMON, anchor, artifact, store};
use crate::threads::{AUTHOR_VIEWER, NewComment, NewThread};

fn new_thread(body: &str) -> NewThread {
    NewThread {
        author_public_id: None,
        version_n: 1,
        anchor: anchor(),
        author_name: "Alex".into(),
        body: body.into(),
        clip: None,
        via_page: false,
    }
}

fn viewer_comment(body: &str) -> NewComment {
    NewComment {
        author_kind: AUTHOR_VIEWER,
        author_name: "Sam".into(),
        author_public_id: None,
        via_session_id: None,
        body: body.into(),
        via_page: false,
    }
}

/// What `st` holds of `aid`'s threads, by [`THREAD_TABLES`].
fn held(st: &Store, aid: &ArtifactId) -> ClaxRows {
    st.with_read(|c| select_threads(c, aid.as_str())).unwrap()
}

/// How many rows of `aid`'s threads `st` holds, the `viewers` rows aside.
fn count(st: &Store, aid: &ArtifactId) -> usize {
    held(st, aid)
        .tables
        .iter()
        .filter(|t| t.table != "viewers")
        .map(|t| t.rows.len())
        .sum()
}

/// An instance with artifact `aid`, a thread with a mention, a reply and
/// a viewer's look, and a clax store holding `aid`'s site copy: `(dirs,
/// instance, clax, aid, thread ID)`.
fn setup() -> (
    (tempfile::TempDir, tempfile::TempDir),
    Store,
    Store,
    ArtifactId,
    String,
) {
    let (da, a) = store();
    let aid = artifact(&a, None);
    let sam = a
        .upsert_viewer("01ARZ3NDEKTSV4RRFFQ69G5FAV", Some("Sam"))
        .unwrap();
    let t = a
        .create_thread(DAEMON, &aid, new_thread("hello @Sam"))
        .unwrap();
    a.add_comment(DAEMON, &t.id, viewer_comment("and again"))
        .unwrap();
    a.mark_looked(&sam.id, &aid, std::slice::from_ref(&t.id))
        .unwrap();
    let (db, b) = store();
    b.import_clax(&a.export_clax(&aid).unwrap()).unwrap();
    ((da, db), a, b, aid, t.id)
}

/// The move's steps, in order (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Fence,
    Export,
    Import,
    Forget,
}

/// Runs the move of `aid` from `a` to `b`, stopping after `stop`.
fn run_until(a: &Store, b: &Store, aid: &ArtifactId, stop: Step) {
    a.begin_threads_move(aid).unwrap();
    if stop == Step::Fence {
        return;
    }
    let rows = a.export_threads(aid).unwrap();
    if stop == Step::Export {
        return;
    }
    b.import_threads(aid, &rows).unwrap();
    if stop == Step::Import {
        return;
    }
    a.forget_threads(aid).unwrap();
}

#[test]
fn the_lists_say_where_every_table_naming_a_thread_or_comment_goes() {
    let (_d, st) = store();
    let tables: Vec<String> = st
        .with_read(|c| {
            Ok(c.prepare(
                "SELECT m.name FROM sqlite_master m WHERE m.type = 'table'
                   AND EXISTS (SELECT 1 FROM pragma_table_info(m.name) p
                                WHERE p.name IN ('thread_id', 'comment_id'))
                 ORDER BY m.name",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    for t in tables {
        let moves = THREAD_TABLES.iter().any(|m| m.name == t);
        let stays = STAYS.iter().any(|(s, _)| *s == t);
        assert!(
            moves != stays,
            "{t}: in exactly one of THREAD_TABLES and STAYS"
        );
    }
    for (s, why) in STAYS {
        assert!(!why.is_empty(), "{s}");
    }
}

#[test]
fn a_move_carries_every_row_and_leaves_none_at_the_instance() {
    let (_d, a, b, aid, tid) = setup();
    let before = held(&a, &aid);
    assert!(
        count(&a, &aid) >= 5,
        "a thread, two comments, a mention, a look"
    );
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(
        held(&b, &aid),
        before,
        "the clax holds what the instance held"
    );
    assert_eq!(count(&a, &aid), 0, "the instance holds none");
    assert_eq!(a.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    assert!(b.threads_held(&aid).unwrap());
    let t = b.get_thread(&tid).unwrap().unwrap();
    assert_eq!(t.comments.len(), 2);
    assert!(a.get_thread(&tid).unwrap().is_none());
}

#[test]
fn a_move_stopped_after_any_step_resumes_to_the_same_end() {
    for stop in [Step::Fence, Step::Export, Step::Import] {
        let (_d, a, b, aid, _) = setup();
        let before = held(&a, &aid);
        run_until(&a, &b, &aid, stop);
        // Until it ends, the instance holds every row, unchanged.
        assert_eq!(held(&a, &aid), before, "{stop:?}");
        assert_eq!(a.threads_move_state(&aid).unwrap(), Some(MoveState::Moving));
        // A start: the move resumes from the export.
        run_until(&a, &b, &aid, Step::Forget);
        assert_eq!(held(&b, &aid), before, "{stop:?}: nothing lost or doubled");
        assert_eq!(count(&a, &aid), 0, "{stop:?}");
        // Ending it again changes nothing.
        a.forget_threads(&aid).unwrap();
        assert_eq!(a.begin_threads_move(&aid).unwrap(), MoveState::Moved);
        assert!(
            a.export_threads(&aid).is_err(),
            "{stop:?}: no export once moved"
        );
        assert_eq!(held(&b, &aid), before);
    }
}

fn fenced(r: Result<impl std::fmt::Debug>) -> bool {
    matches!(&r, Err(CoreError::Db(e)) if e.to_string().contains("threads_moved"))
}

#[test]
fn the_instance_takes_no_write_of_a_fenced_artifacts_threads() {
    let (_d, a, _b, aid, tid) = setup();
    let other = artifact(&a, None);
    a.begin_threads_move(&aid).unwrap();
    let before = held(&a, &aid);
    assert!(fenced(a.add_comment(DAEMON, &tid, viewer_comment("late"))));
    assert!(fenced(a.create_thread(DAEMON, &aid, new_thread("new"))));
    assert!(fenced(a.resolve_thread(DAEMON, &tid, "viewer:anonymous")));
    let sam = a.upsert_viewer("01ARZ3NDEKTSV4RRFFQ69G5FAV", None).unwrap();
    assert!(fenced(a.mark_looked(
        &sam.id,
        &aid,
        std::slice::from_ref(&tid)
    )));
    assert_eq!(held(&a, &aid), before, "nothing changed");
    // Another artifact's threads are untouched by the fence.
    let t = a.create_thread(DAEMON, &other, new_thread("fine")).unwrap();
    a.add_comment(DAEMON, &t.id, viewer_comment("still"))
        .unwrap();
}

/// Writes a feedback row of comment `cid` of thread `tid` in `st`.
fn deliver_row(st: &Store, tid: &str, cid: &str) -> Result<()> {
    st.with_tx(|tx| {
        tx.execute(
            "INSERT INTO feedback (id, thread_id, comment_id, target_session_id, created_at)
             VALUES (?1, ?2, ?3, 's1', 'x')",
            params![clax_core::ids::new_ulid(), tid, cid],
        )?;
        Ok(())
    })
}

#[test]
fn no_delivery_is_made_of_a_fenced_artifacts_thread_and_its_move_ends() {
    let (_d, a, b, aid, tid) = setup();
    let cid = a.get_thread(&tid).unwrap().unwrap().comments[0].id.clone();
    a.begin_threads_move(&aid).unwrap();
    assert!(fenced(deliver_row(&a, &tid, &cid)), "no row while it moves");
    let rows = a.export_threads(&aid).unwrap();
    b.import_threads(&aid, &rows).unwrap();
    a.forget_threads(&aid).unwrap();
    assert_eq!(a.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    // Once moved, the instance delivers it again: its feedback rows name
    // the thread and comment its own store holds.
    deliver_row(&a, &tid, &cid).unwrap();
}

#[test]
fn a_clax_that_wrote_its_threads_takes_no_import() {
    let (_d, a, b, aid, tid) = setup();
    run_until(&a, &b, &aid, Step::Import);
    let rows = a.export_threads(&aid).unwrap();
    b.import_threads(&aid, &rows).unwrap();
    b.add_comment(DAEMON, &tid, viewer_comment("at the clax"))
        .unwrap();
    let e = b.import_threads(&aid, &rows).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "threads_written",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(b.get_thread(&tid).unwrap().unwrap().comments.len(), 3);
}

#[test]
fn a_move_begins_for_any_artifact_and_refuses_a_kept_one() {
    let (_d, a, _b, aid, _) = setup();
    assert_eq!(a.begin_threads_move(&aid).unwrap(), MoveState::Moving);
    let (_d2, a, _b2, aid, _) = setup();
    a.with_tx(|tx| {
        tx.execute(
            "UPDATE threads SET queue_id = 'q_reports' WHERE artifact_id = ?1",
            params![aid.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    let e = a.begin_threads_move(&aid).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "threads_not_movable",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(a.threads_move_state(&aid).unwrap(), None, "nothing fenced");
}

/// A thread with a ClaxBot follow-up queued moves: the queue stays the
/// instance's, and what a follow-up reads of the thread (its artifact and
/// status) the instance answers from its summary.
#[test]
fn a_thread_with_a_queued_claxbot_follow_up_moves_and_keeps_its_queue() {
    let (_d, a, b, aid, tid) = setup();
    a.with_tx(|tx| {
        tx.execute(
            "INSERT INTO bot_follow_ups (thread_id, person, queued_at)
             VALUES (?1, '*owner', '2026-01-01T00:00:00Z')",
            params![tid],
        )?;
        Ok(())
    })
    .unwrap();
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(a.get_thread(&tid).unwrap(), None, "moved");
    assert_eq!(a.follow_ups(&tid).unwrap(), ["*owner"]);
    assert_eq!(
        a.waiting_follow_up_threads().unwrap(),
        std::slice::from_ref(&tid)
    );
    let f = a.facts_thread(&tid).unwrap().expect("its summary");
    assert_eq!(
        (f.artifact_id.as_str(), f.status.as_str()),
        (aid.as_str(), "open")
    );
}

/// The kinds of `st`'s audit records of `aid`, in order.
fn kinds(st: &Store, aid: &ArtifactId) -> Vec<String> {
    st.events_after(0, 1000)
        .unwrap()
        .into_iter()
        .filter(|r| r.ids.artifact.as_deref() == Some(aid.as_str()))
        .map(|r| r.kind)
        .collect()
}

#[test]
fn a_clax_tells_the_instance_its_thread_records_once_however_often_sent() {
    let (_d, a, b, aid, tid) = setup();
    run_until(&a, &b, &aid, Step::Forget);
    let at_instance = kinds(&a, &aid);
    // At the clax: a comment, and a new thread.
    b.add_comment(DAEMON, &tid, viewer_comment("from the clax"))
        .unwrap();
    let t2 = b.create_thread(DAEMON, &aid, new_thread("second")).unwrap();
    assert!(
        kinds(&b, &aid)
            .iter()
            .all(|k| !k.starts_with("thread.") && !k.starts_with("comment.")),
        "the clax's history keeps none of them"
    );
    let ops = b.clax_outbox(&aid, 100).unwrap();
    assert_eq!(
        ops.iter().map(|o| o.kind.as_str()).collect::<Vec<_>>(),
        [
            "audit",
            "comment.sends",
            "thread.summary",
            "quickstart.stop",
            "comment.sends",
            "audit",
            "audit",
            "thread.summary"
        ]
    );
    assert_eq!(kinds(&a, &aid), at_instance, "not yet delivered");
    assert_eq!(a.apply_clax_ops(&aid, &ops).unwrap(), 8);
    let want: Vec<String> = at_instance
        .iter()
        .cloned()
        .chain(["comment.add", "thread.open", "comment.add"].map(String::from))
        .collect();
    assert_eq!(kinds(&a, &aid), want);
    // Delivered again, whole or in part, out of order: nothing changes.
    assert_eq!(a.apply_clax_ops(&aid, &ops).unwrap(), 0);
    let mut back = ops.clone();
    back.reverse();
    assert_eq!(a.apply_clax_ops(&aid, &back[..2]).unwrap(), 0);
    assert_eq!(kinds(&a, &aid), want);
    let records = a.events_after(0, 1000).unwrap();
    assert!(
        records
            .iter()
            .any(|r| r.kind == "thread.open" && r.ids.thread.as_deref() == Some(t2.id.as_str()))
    );
    b.clax_outbox_taken(&aid, ops.last().unwrap().seq).unwrap();
    assert!(b.clax_outbox(&aid, 100).unwrap().is_empty());
}

#[test]
fn the_instance_applies_no_operation_of_another_artifact_or_kind() {
    let (_d, a, b, aid, tid) = setup();
    run_until(&a, &b, &aid, Step::Forget);
    b.add_comment(DAEMON, &tid, viewer_comment("x")).unwrap();
    let ops = b.clax_outbox(&aid, 100).unwrap();
    let other = artifact(&a, None);
    let before = a.events_after(0, 1000).unwrap().len();
    let e = a.apply_clax_ops(&other, &ops).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "clax_op",
                ..
            }
        ),
        "{e:?}"
    );
    let mut unknown = ops.clone();
    unknown.push(ClaxOp {
        seq: ops.last().unwrap().seq + 1,
        op_id: "x".into(),
        kind: "inbox.later".into(),
        body: serde_json::json!({}),
        created_at: String::new(),
    });
    let e = a.apply_clax_ops(&aid, &unknown).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "clax_op",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(
        a.events_after(0, 1000).unwrap().len(),
        before,
        "nothing applied"
    );
}

#[test]
fn a_thread_at_the_clax_stops_the_instances_quickstart() {
    let (_d, a, b, aid, _) = setup();
    let now = a.now();
    for st in [&a, &b] {
        st.with_tx(|tx| {
            tx.execute(
                "INSERT INTO quickstarts (person, artifact_id, seeded_at) VALUES ('', ?1, ?2)",
                params![aid.as_str(), now],
            )?;
            Ok(())
        })
        .unwrap();
    }
    run_until(&a, &b, &aid, Step::Forget);
    b.create_thread(DAEMON, &aid, new_thread("hi")).unwrap();
    let stopped = |st: &Store| -> Option<String> {
        st.with_read(|c| {
            Ok(c.query_row(
                "SELECT stopped_at FROM quickstarts WHERE artifact_id = ?1",
                params![aid.as_str()],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    };
    assert!(stopped(&a).is_none());
    a.apply_clax_ops(&aid, &b.clax_outbox(&aid, 100).unwrap())
        .unwrap();
    assert!(stopped(&a).is_some());
}

#[test]
fn a_store_that_holds_no_moved_threads_writes_no_outbox() {
    let (_d, a, _b, aid, tid) = setup();
    a.add_comment(DAEMON, &tid, viewer_comment("local"))
        .unwrap();
    assert!(a.clax_outbox(&aid, 10).unwrap().is_empty());
    assert!(kinds(&a, &aid).contains(&"comment.add".to_string()));
}

/// `(comment authors, mentions, lookers' viewer rows)` of `aid`'s threads
/// in `st`.
fn people(st: &Store, aid: &ArtifactId) -> (Vec<String>, Vec<String>, Vec<String>) {
    let list = |sql: &str| -> Vec<String> {
        st.with_read(|c| {
            Ok(c.prepare(sql)?
                .query_map(params![aid.as_str()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap()
    };
    (
        list(
            "SELECT COALESCE(c.author_public_id, '-') FROM comments c JOIN threads t ON t.id = c.thread_id
              WHERE t.artifact_id = ?1 ORDER BY c.created_at, c.id",
        ),
        list(
            "SELECT m.public_id FROM mentions m JOIN comments c ON c.id = m.comment_id
              JOIN threads t ON t.id = c.thread_id WHERE t.artifact_id = ?1 ORDER BY 1",
        ),
        list(
            "SELECT v.viewer_id FROM viewer_threads v JOIN threads t ON t.id = v.thread_id
              WHERE t.artifact_id = ?1 ORDER BY 1",
        ),
    )
}

/// An instance where viewer Sam wrote and is mentioned in a thread of
/// `aid` and looked at it, viewer Kim exists, and a clax store holds
/// `aid`'s site copy: `(dirs, instance, clax, aid, sam, kim)`.
fn with_people() -> (
    (tempfile::TempDir, tempfile::TempDir),
    Store,
    Store,
    ArtifactId,
    clax_core::model::Viewer,
    clax_core::model::Viewer,
) {
    let (da, a) = store();
    let aid = artifact(&a, None);
    let sam = a
        .upsert_viewer("01ARZ3NDEKTSV4RRFFQ69G5FAV", Some("Sam"))
        .unwrap();
    let kim = a
        .upsert_viewer("01ARZ3NDEKTSV4RRFFQ69G5FAW", Some("Kim"))
        .unwrap();
    let t = a
        .create_thread(
            DAEMON,
            &aid,
            NewThread {
                author_public_id: Some(sam.public_id.clone()),
                ..new_thread("me, @Sam")
            },
        )
        .unwrap();
    a.mark_looked(&sam.id, &aid, std::slice::from_ref(&t.id))
        .unwrap();
    let (db, b) = store();
    b.import_clax(&a.export_clax(&aid).unwrap()).unwrap();
    ((da, db), a, b, aid, sam, kim)
}

fn fold_into(st: &Store, from: &clax_core::model::Viewer, into: &clax_core::model::Viewer) {
    st.with_tx(|tx| crate::viewers::fold(st, DAEMON, tx, from, into))
        .unwrap();
}

#[test]
fn a_viewer_fold_reaches_moved_threads_through_the_log_once() {
    let (_d, a, b, aid, sam, kim) = with_people();
    let (_c, control) = {
        // The same fold where nothing moved.
        let (_d2, c, _, caid, csam, ckim) = with_people();
        fold_into(&c, &csam, &ckim);
        let p = people(&c, &caid);
        (_d2, (p, csam, ckim))
    };
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(
        people(&b, &aid),
        (
            vec![sam.public_id.clone()],
            vec![sam.public_id.clone()],
            vec![sam.id.clone()]
        )
    );
    fold_into(&a, &sam, &kim);
    let mark = b.thread_fold_mark(&aid).unwrap();
    let folds = a.app_data_folds_after(mark).unwrap();
    assert_eq!(folds.len(), 1);
    let newest = b.fold_threads(&aid, &folds).unwrap();
    assert_eq!(newest, folds[0].seq);
    let want = (
        vec![kim.public_id.clone()],
        vec![kim.public_id.clone()],
        vec![kim.id.clone()],
    );
    assert_eq!(people(&b, &aid), want);
    // As where nothing moved, in that store's own viewers.
    let ((authors, mentions, looks), _, ckim) = control;
    assert_eq!(
        (authors, mentions, looks),
        (
            vec![ckim.public_id.clone()],
            vec![ckim.public_id.clone()],
            vec![ckim.id.clone()]
        )
    );
    // Delivered again: nothing changes.
    assert_eq!(b.fold_threads(&aid, &folds).unwrap(), newest);
    assert_eq!(people(&b, &aid), want);
}

#[test]
fn a_fold_while_threads_move_is_carried_by_the_export_and_not_applied_twice() {
    let (_d, a, b, aid, sam, kim) = with_people();
    run_until(&a, &b, &aid, Step::Fence);
    fold_into(&a, &sam, &kim);
    let export = a.export_threads(&aid).unwrap();
    assert_eq!(export.fold_seq, a.fold_newest().unwrap());
    b.import_threads(&aid, &export).unwrap();
    a.forget_threads(&aid).unwrap();
    let want = (
        vec![kim.public_id.clone()],
        vec![kim.public_id.clone()],
        vec![kim.id.clone()],
    );
    assert_eq!(people(&b, &aid), want);
    let folds = a.app_data_folds_after(0).unwrap();
    assert_eq!(b.fold_threads(&aid, &folds).unwrap(), export.fold_seq);
    assert_eq!(people(&b, &aid), want);
    // The fence is back after the fold: the instance takes no other write.
    assert!(a.threads_move_state(&aid).unwrap() == Some(MoveState::Moved));
}

/// `(kind, recipient, read)` of `st`'s inbox items of `aid`'s threads.
fn inbox(st: &Store, aid: &ArtifactId) -> Vec<(String, Option<String>, bool)> {
    st.with_read(|c| {
        Ok(c.prepare(
            "SELECT kind, recipient, read_at IS NOT NULL FROM inbox_items
              WHERE artifact_id = ?1 AND thread_id IS NOT NULL ORDER BY seq",
        )?
        .query_map(params![aid.as_str()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
    })
    .unwrap()
}

fn agent_reply(body: &str) -> NewComment {
    NewComment {
        author_kind: crate::threads::AUTHOR_AGENT,
        author_name: "claude".into(),
        author_public_id: None,
        via_session_id: Some("s_agent".into()),
        body: body.into(),
        via_page: false,
    }
}

/// An instance whose owner started a thread of `aid`: `(dirs, instance,
/// clax, aid, thread ID, owner)`, the clax holding `aid`'s site copy.
fn owners_thread() -> (
    (tempfile::TempDir, tempfile::TempDir),
    Store,
    Store,
    ArtifactId,
    String,
    clax_core::model::Viewer,
) {
    let (da, a) = store();
    let owner = a.owner_viewer(true).unwrap();
    let aid = artifact(&a, None);
    let t = a
        .create_thread(
            DAEMON,
            &aid,
            NewThread {
                author_public_id: Some(owner.public_id.clone()),
                ..new_thread("please fix")
            },
        )
        .unwrap();
    let (db, b) = store();
    b.import_clax(&a.export_clax(&aid).unwrap()).unwrap();
    ((da, db), a, b, aid, t.id, owner)
}

#[test]
fn an_agents_reply_at_the_clax_reaches_the_instances_inbox_once_as_in_one_store() {
    // One store: the owner's reply item, read once they look.
    let (_c, c, _, caid, ctid, cowner) = owners_thread();
    c.add_comment(DAEMON, &ctid, agent_reply("done")).unwrap();
    let one = inbox(&c, &caid);
    c.mark_looked(&cowner.id, &caid, std::slice::from_ref(&ctid))
        .unwrap();
    let one_read = inbox(&c, &caid);
    assert_eq!(one.len(), 1);
    assert!(one_read[0].2);

    let (_d, a, b, aid, tid, owner) = owners_thread();
    run_until(&a, &b, &aid, Step::Forget);
    b.add_comment(DAEMON, &tid, agent_reply("done")).unwrap();
    assert!(inbox(&b, &aid).is_empty(), "the clax keeps no inbox");
    assert!(inbox(&a, &aid).is_empty(), "not yet delivered");
    let ops = b.clax_outbox(&aid, 100).unwrap();
    a.apply_clax_ops(&aid, &ops).unwrap();
    assert_eq!(inbox(&a, &aid), one);
    a.apply_clax_ops(&aid, &ops).unwrap();
    assert_eq!(inbox(&a, &aid), one, "delivered twice, made once");
    b.clax_outbox_taken(&aid, ops.last().unwrap().seq).unwrap();
    b.mark_looked(&owner.id, &aid, std::slice::from_ref(&tid))
        .unwrap();
    a.apply_clax_ops(&aid, &b.clax_outbox(&aid, 100).unwrap())
        .unwrap();
    assert_eq!(inbox(&a, &aid), one_read);
}

/// What `st` shows `viewer` of `aid` and of its people: the attention
/// summary, the threads they looked at, and the artifact's people, with
/// each thread ID of `tids` named by its place (`t0`, `t1`, …) and each
/// public ID of `who` by its place (`p0`, `p1`, …).
fn shown(
    st: &Store,
    aid: &ArtifactId,
    viewer: &clax_core::model::Viewer,
    tids: &[String],
    who: &[&clax_core::model::Viewer],
) -> String {
    let a = st.attention(&viewer.id, aid).unwrap();
    let all = st.attention_all(&viewer.id).unwrap();
    let one = st.attention_one(&viewer.id, aid).unwrap();
    let people = st.participants(aid).unwrap().people;
    let mut s = serde_json::json!({
        "summary": a.summary,
        "looked": a.looked.keys().collect::<Vec<_>>(),
        "all": all.get(aid.as_str()),
        "one": one,
        "people": people,
    })
    .to_string();
    for (i, t) in tids.iter().enumerate() {
        s = s.replace(t.as_str(), &format!("t{i}"));
    }
    for (i, v) in who.iter().enumerate() {
        s = s.replace(v.public_id.as_str(), &format!("p{i}"));
    }
    s
}

/// The first thread of `aid` in `st`.
fn first(st: &Store, aid: &ArtifactId) -> String {
    st.with_read(|c| {
        Ok(c.query_row(
            "SELECT id FROM threads WHERE artifact_id = ?1 ORDER BY created_at, id LIMIT 1",
            params![aid.as_str()],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

/// Delivers `b`'s outbox of `aid` to `a` twice and drops it at `b`.
fn deliver(a: &Store, b: &Store, aid: &ArtifactId) {
    let ops = b.clax_outbox(aid, 1000).unwrap();
    a.apply_clax_ops(aid, &ops).unwrap();
    a.apply_clax_ops(aid, &ops).unwrap();
    if let Some(last) = ops.last() {
        b.clax_outbox_taken(aid, last.seq).unwrap();
    }
}

#[test]
fn the_instance_shows_attention_and_people_of_moved_threads_as_of_its_own() {
    let (_d, a, b, aid, sam, kim) = with_people();
    let tid0 = first(&a, &aid);
    // Kim replied, and a version addressed the thread after Sam's look.
    a.add_comment(
        DAEMON,
        &tid0,
        NewComment {
            author_public_id: Some(kim.public_id.clone()),
            ..viewer_comment("me too")
        },
    )
    .unwrap();
    a.with_tx(|tx| {
        tx.execute(
            "INSERT INTO version_threads (artifact_id, version_n, thread_id, source, created_at)
             VALUES (?1, 1, ?2, 'explicit', '9999-01-01T00:00:00Z')",
            params![aid.as_str(), tid0],
        )?;
        Ok(())
    })
    .unwrap();
    a.mark_seen(&sam.id, &aid, 1).unwrap();
    let tids = vec![tid0.clone()];
    let before = (
        shown(&a, &aid, &sam, &tids, &[&sam, &kim]),
        shown(&a, &aid, &kim, &tids, &[&sam, &kim]),
    );
    assert!(before.0.contains("\"addressed\":[\"t0\"]"), "{}", before.0);
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(count(&a, &aid), 0);
    assert_eq!(
        (
            shown(&a, &aid, &sam, &tids, &[&sam, &kim]),
            shown(&a, &aid, &kim, &tids, &[&sam, &kim])
        ),
        before,
        "the instance shows what it showed before the move"
    );
}

#[test]
fn the_instance_shows_attention_and_people_of_writes_at_the_clax_as_in_one_store() {
    let (_c, c, _, caid, csam, ckim) = with_people();
    let (_d, a, b, aid, sam, kim) = with_people();
    let (mut ctids, mut tids) = (vec![first(&c, &caid)], vec![first(&a, &aid)]);
    run_until(&a, &b, &aid, Step::Forget);
    deliver(&a, &b, &aid);
    let same = |ctids: &[String], tids: &[String], what: &str| {
        assert_eq!(
            (
                shown(&a, &aid, &sam, tids, &[&sam, &kim]),
                shown(&a, &aid, &kim, tids, &[&sam, &kim])
            ),
            (
                shown(&c, &caid, &csam, ctids, &[&csam, &ckim]),
                shown(&c, &caid, &ckim, ctids, &[&csam, &ckim])
            ),
            "{what}"
        );
    };
    same(&ctids, &tids, "moved");
    let by = |who: &clax_core::model::Viewer, body: &str| NewComment {
        author_public_id: Some(who.public_id.clone()),
        ..viewer_comment(body)
    };
    c.add_comment(DAEMON, &ctids[0], by(&ckim, "me too"))
        .unwrap();
    b.add_comment(DAEMON, &tids[0], by(&kim, "me too")).unwrap();
    deliver(&a, &b, &aid);
    same(&ctids, &tids, "Kim replied");
    let kims = |st: &Store, aid: &ArtifactId, kim: &clax_core::model::Viewer| {
        st.create_thread(
            DAEMON,
            aid,
            NewThread {
                author_public_id: Some(kim.public_id.clone()),
                ..new_thread("another")
            },
        )
        .unwrap()
        .id
    };
    ctids.push(kims(&c, &caid, &ckim));
    tids.push(kims(&b, &aid, &kim));
    deliver(&a, &b, &aid);
    same(&ctids, &tids, "Kim started a thread");
    c.add_comment(DAEMON, &ctids[1], agent_reply("on it"))
        .unwrap();
    b.add_comment(DAEMON, &tids[1], agent_reply("on it"))
        .unwrap();
    deliver(&a, &b, &aid);
    same(&ctids, &tids, "an agent replied");
    c.resolve_thread(DAEMON, &ctids[0], &format!("viewer:{}", csam.public_id))
        .unwrap();
    b.resolve_thread(DAEMON, &tids[0], &format!("viewer:{}", sam.public_id))
        .unwrap();
    deliver(&a, &b, &aid);
    same(&ctids, &tids, "Sam resolved");
    c.mark_looked(&csam.id, &caid, &ctids).unwrap();
    b.mark_looked(&sam.id, &aid, &tids).unwrap();
    deliver(&a, &b, &aid);
    same(&ctids, &tids, "Sam looked");
    assert_eq!(count(&a, &aid), 0, "the instance holds no thread rows");
}

#[test]
fn a_fold_at_the_instance_reaches_the_summaries_of_moved_threads() {
    let (_c, c, _, caid, csam, ckim) = with_people();
    let (_d, a, b, aid, sam, kim) = with_people();
    let (ctids, tids) = (vec![first(&c, &caid)], vec![first(&a, &aid)]);
    run_until(&a, &b, &aid, Step::Forget);
    fold_into(&c, &csam, &ckim);
    fold_into(&a, &sam, &kim);
    assert_eq!(
        shown(&a, &aid, &kim, &tids, &[&sam, &kim]),
        shown(&c, &caid, &ckim, &ctids, &[&csam, &ckim]),
        "folded at the instance"
    );
    // A write at the clax before it heard of the fold, then the fold.
    b.add_comment(DAEMON, &tids[0], agent_reply("stale"))
        .unwrap();
    c.add_comment(DAEMON, &ctids[0], agent_reply("stale"))
        .unwrap();
    deliver(&a, &b, &aid);
    assert_eq!(
        shown(&a, &aid, &kim, &tids, &[&sam, &kim]),
        shown(&c, &caid, &ckim, &ctids, &[&csam, &ckim]),
        "a summary written before the clax applied the fold"
    );
    let folds = a
        .app_data_folds_after(b.thread_fold_mark(&aid).unwrap())
        .unwrap();
    b.fold_threads(&aid, &folds).unwrap();
    deliver(&a, &b, &aid);
    assert_eq!(
        shown(&a, &aid, &kim, &tids, &[&sam, &kim]),
        shown(&c, &caid, &ckim, &ctids, &[&csam, &ckim]),
        "and after it"
    );
}

/// Publishes the next version of `aid` in `st` by session `sid`, with
/// `note`, addressing `tids`.
fn publish_addressing(st: &Store, aid: &ArtifactId, sid: &str, tids: &[&str]) {
    let current = st.get_artifact(aid).unwrap().unwrap().current_version;
    let req: clax_core::publish::PublishRequest = serde_json::from_value(serde_json::json!({
        "contract": "clax@1.0",
        "if_version": current,
        "note": "fixed",
        "addresses": tids,
        "files": {"index.html": {"content": "<main><h2>Quarterly goals</h2></main>", "encoding": "utf8"}}
    }))
    .unwrap();
    st.publish_version(
        DAEMON,
        aid,
        clax_core::publish::validate(req).unwrap(),
        Some(sid),
    )
    .unwrap();
}

/// `(kind, recipient, whether its text has the addressed thread's
/// quote)` of `st`'s version items of `aid`.
fn version_items(st: &Store, aid: &ArtifactId) -> Vec<(String, Option<String>, bool)> {
    st.with_read(|c| {
        Ok(c.prepare(
            "SELECT kind, recipient,
                    seq IN (SELECT rowid FROM inbox_fts WHERE inbox_fts MATCH 'quarterly')
               FROM inbox_items
              WHERE artifact_id = ?1 AND kind = 'version' ORDER BY seq",
        )?
        .query_map(params![aid.as_str()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
    })
    .unwrap()
}

/// `(version, its addresses)` of each version of `aid` in `st`, each
/// thread ID named by its place in `tids`.
fn addresses(st: &Store, aid: &ArtifactId, tids: &[String]) -> Vec<(u32, Vec<String>)> {
    st.list_versions(aid)
        .unwrap()
        .into_iter()
        .map(|v| {
            let named = v
                .addresses
                .iter()
                .map(|a| match tids.iter().position(|t| t == a) {
                    Some(i) => format!("t{i}"),
                    None => a.clone(),
                })
                .collect();
            (v.n, named)
        })
        .collect()
}

#[test]
fn a_publish_addressing_moved_threads_reads_and_links_them_as_in_one_store() {
    let (_c, c, _, caid, ctid, cowner) = owners_thread();
    let csid = crate::test_util::session(&c, "claude-code", "h1");
    publish_addressing(&c, &caid, &csid, &[&ctid]);
    let (_d, a, b, aid, tid, owner) = owners_thread();
    let sid = crate::test_util::session(&a, "claude-code", "h1");
    run_until(&a, &b, &aid, Step::Forget);
    publish_addressing(&a, &aid, &sid, &[&tid]);
    // The instance: its version item, the version's addresses and the
    // owner's attention, as in one store, at once.
    let one = version_items(&c, &caid);
    assert!(one.len() == 1 && one[0].2, "{one:?}");
    assert_eq!(version_items(&a, &aid), one);
    assert_eq!(
        addresses(&a, &aid, std::slice::from_ref(&tid)),
        addresses(&c, &caid, std::slice::from_ref(&ctid))
    );
    let tids = [tid.clone()];
    let ctids = [ctid.clone()];
    assert_eq!(
        shown(&a, &aid, &owner, &tids, &[&owner]),
        shown(&c, &caid, &cowner, &ctids, &[&cowner])
    );
    assert_eq!(count(&a, &aid), 0, "the instance holds no thread rows");
    // The clax takes the link, once however often it is handed.
    let ops = a.threads_inbound(&aid, 100).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 1);
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 0);
    a.threads_inbound_taken(&aid, ops[0].seq).unwrap();
    assert!(a.threads_inbound(&aid, 100).unwrap().is_empty());
    assert_eq!(
        b.addressed_in(&tid).unwrap(),
        c.addressed_in(&ctid).unwrap()
    );
    deliver(&a, &b, &aid);
    assert_eq!(
        addresses(&a, &aid, std::slice::from_ref(&tid)),
        addresses(&c, &caid, std::slice::from_ref(&ctid))
    );
    assert_eq!(
        shown(&a, &aid, &owner, &tids, &[&owner]),
        shown(&c, &caid, &cowner, &ctids, &[&cowner])
    );
}

#[test]
fn a_clax_takes_no_handed_operation_of_another_artifact_or_kind() {
    let (_d, a, b, aid, tid, _owner) = owners_thread();
    let sid = crate::test_util::session(&a, "claude-code", "h1");
    run_until(&a, &b, &aid, Step::Forget);
    publish_addressing(&a, &aid, &sid, &[&tid]);
    let ops = a.threads_inbound(&aid, 100).unwrap();
    let other = artifact(&b, None);
    assert!(
        b.apply_thread_ops(&other, &ops).is_err(),
        "another artifact's"
    );
    let mut unknown = ops.clone();
    unknown[0].kind = "nope".into();
    assert!(b.apply_thread_ops(&aid, &unknown).is_err());
    assert!(b.addressed_in(&tid).unwrap().is_empty());
}

/// A `version.link` for a thread no longer in the clax's store (re-filed
/// onto another page since, `crate::thread_transfer`) is passed over and
/// recorded as applied: the operations after it apply, and none of the
/// batch is handed again.
#[test]
fn a_clax_passes_over_a_link_to_a_thread_it_no_longer_holds() {
    let (_d, a, b, aid, tid, _owner) = owners_thread();
    let sid = crate::test_util::session(&a, "claude-code", "h1");
    run_until(&a, &b, &aid, Step::Forget);
    publish_addressing(&a, &aid, &sid, &[&tid]);
    let mut ops = a.threads_inbound(&aid, 100).unwrap();
    assert_eq!(ops.len(), 1);
    let mut gone = ops[0].clone();
    gone.op_id = "op_gone".into();
    gone.body["thread_id"] = serde_json::json!("t_gone");
    for o in &mut ops {
        o.seq += 1;
    }
    gone.seq = 1;
    ops.insert(0, gone);
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 2);
    assert_eq!(b.addressed_in(&tid).unwrap(), [2]);
    assert!(b.addressed_in("t_gone").unwrap().is_empty());
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 0, "each once");
}

/// A live page's threads move as any artifact's do: a re-filing carries
/// each thread between the stores of its two pages
/// (`crate::thread_transfer`).
#[test]
fn a_live_page_is_no_reason_to_refuse_a_move() {
    let (_d, a, _b, aid, _tid) = setup();
    a.with_tx(|tx| {
        tx.execute(
            "INSERT INTO live_pages (artifact_id, origin, path, created_at)
             VALUES (?1, 'http://localhost:3000', '/', '2026-01-01T00:00:00Z')",
            params![aid.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        a.with_read(|c| super::move_refusal(c, aid.as_str()))
            .unwrap(),
        None
    );
}

#[test]
fn a_quickstart_whose_threads_moved_is_touched_as_in_one_store() {
    let (_d, a, b, aid, _) = setup();
    a.with_tx(|tx| {
        tx.execute(
            "INSERT INTO quickstarts (person, artifact_id, release, version_n, seeded_at)
             VALUES ('*owner', ?1, 'a', 1, '2026-10-15T10:00:00Z')",
            params![aid.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(count(&a, &aid), 0, "the instance holds none of its threads");
    // Its threads are summarised at the instance: an update finds it
    // touched, as it would with the rows here, and stops for good.
    assert!(matches!(
        a.apply_rule("*owner").unwrap(),
        crate::quickstart::Rule::Stopped
    ));
    assert!(a.quickstart_of(None).unwrap().unwrap().stopped_at.is_some());
}

/// A thread a job answers moves with its clax: the job keeps naming it,
/// may name it again by its facts, and lets it go when the thread is
/// deleted at its own store.
#[test]
fn a_jobs_threads_move_and_the_job_follows_them_by_their_facts() {
    let (_d, a, b, aid, tid) = setup();
    a.create_job(crate::jobs::NewJob {
        id: "j1".into(),
        client: "cli".into(),
        kind: "change".into(),
        artifact_id: Some(aid.as_str().into()),
        title: None,
        input: serde_json::json!({}),
        plan: None,
    })
    .unwrap();
    let cid = a.get_thread(&tid).unwrap().unwrap().comments[0].id.clone();
    a.set_job_thread("j1", &tid, &cid, false).unwrap();
    run_until(&a, &b, &aid, Step::Forget);
    assert_eq!(a.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    a.set_job_thread("j1", &tid, &cid, true).unwrap();
    let jobs = |st: &Store| -> i64 {
        st.with_read(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM job_threads WHERE thread_id = ?1",
                [&tid],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    };
    assert_eq!(jobs(&a), 1);
    b.delete_thread(DAEMON, &tid).unwrap();
    let ops = b.clax_outbox(&aid, 100).unwrap();
    a.apply_clax_ops(&aid, &ops).unwrap();
    assert_eq!(jobs(&a), 0);
}

/// An external artifact is a deployer's record, not a clax: its threads
/// (a queue's reports) are the instance's, and never move.
#[test]
fn an_external_artifacts_threads_stay_at_the_instance() {
    let (_d, a, _b, aid, _tid) = setup();
    a.with_tx(|tx| {
        tx.execute(
            "INSERT INTO external_artifacts (artifact_id, namespace, external_id, url)
             VALUES (?1, 'app', 'x1', 'https://app.example/x1')",
            params![aid.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    let e = a.begin_threads_move(&aid).unwrap_err();
    assert!(
        matches!(&e, CoreError::Invalid { code: "threads_not_movable", message } if message.contains("external artifact")),
        "{e:?}"
    );
}
