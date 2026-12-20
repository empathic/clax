use super::*;
use crate::sessions::RegisterSession;
use crate::test_util::{DAEMON, anchor, artifact, store};
use crate::threads::{AUTHOR_AGENT, AUTHOR_VIEWER, NewComment, NewThread, ThreadExtras};

/// An instance with artifact `aid`: a thread an agent's session replied
/// to (so it owns it), a viewer's comment, a second thread, resolved;
/// and a clax store holding `aid`'s site copy. `(dirs, instance, clax,
/// aid, thread IDs)`.
#[allow(clippy::type_complexity)]
fn setup() -> (
    (tempfile::TempDir, tempfile::TempDir),
    Store,
    Store,
    ArtifactId,
    Vec<String>,
) {
    let (da, a) = store();
    let aid = artifact(&a, None);
    let sid = a
        .register_session(
            DAEMON,
            RegisterSession {
                harness: "claude".into(),
                cwd: "/w".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let thread = |body: &str| NewThread {
        author_public_id: None,
        version_n: 1,
        anchor: anchor(),
        author_name: "Alex".into(),
        body: body.into(),
        clip: None,
        via_page: false,
    };
    let t1 = a
        .create_thread(DAEMON, &aid, thread("make it blue"))
        .unwrap();
    a.add_agent_reply(
        DAEMON,
        &t1.id,
        NewComment {
            author_kind: AUTHOR_AGENT,
            author_name: "claude".into(),
            author_public_id: None,
            via_session_id: Some(sid),
            body: "on it".into(),
            via_page: false,
        },
        None,
    )
    .unwrap();
    a.add_comment(
        DAEMON,
        &t1.id,
        NewComment {
            author_kind: AUTHOR_VIEWER,
            author_name: "Sam".into(),
            author_public_id: None,
            via_session_id: None,
            body: "thanks".into(),
            via_page: false,
        },
    )
    .unwrap();
    let t2 = a
        .create_thread(DAEMON, &aid, thread("and the title"))
        .unwrap();
    a.resolve_thread(DAEMON, &t2.id, "viewer:anonymous")
        .unwrap();
    let (db, b) = store();
    b.import_clax(&a.export_clax(&aid).unwrap()).unwrap();
    ((da, db), a, b, aid, vec![t1.id, t2.id])
}

/// Moves `aid`'s threads from `a` to `b`.
fn moved(a: &Store, b: &Store, aid: &ArtifactId) {
    a.begin_threads_move(aid).unwrap();
    b.import_threads(aid, &a.export_threads(aid).unwrap())
        .unwrap();
    a.forget_threads(aid).unwrap();
}

/// What a view of `threads` reads, at one store.
fn read_here(st: &Store, threads: &[Thread]) -> Vec<ThreadExtras> {
    st.thread_extras(threads, false).unwrap()
}

/// What the instance `a` reads of `call` answered by `b`.
fn read_held(
    a: &Store,
    b: &Store,
    aid: &ArtifactId,
    call: &ThreadCall,
) -> (Vec<Thread>, Vec<ThreadExtras>, Option<String>) {
    let held = b.serve_thread_call(aid, call).unwrap();
    // Over the wire, as JSON.
    let held: HeldThreads = serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();
    let (threads, sides) = a.take_held(held.threads).unwrap();
    let extras = a.thread_extras_with(&threads, Some(&sides), false).unwrap();
    (threads, extras, held.next)
}

#[test]
fn the_instance_reads_moved_threads_as_one_store_does() {
    let (_d, a, b, aid, tids) = setup();
    let one = a.get_thread(&tids[0]).unwrap().unwrap();
    assert!(one.comments[1].via_harness.is_some(), "an agent's reply");
    let one_extras = read_here(&a, std::slice::from_ref(&one));
    assert!(one_extras[0].owner.is_some(), "its replying agent owns it");
    let (page, next) = a.list_threads(&aid, true, None, 1).unwrap();
    let page_extras = read_here(&a, &page);

    moved(&a, &b, &aid);
    assert!(
        a.get_thread(&tids[0]).unwrap().is_none(),
        "the instance holds none"
    );

    let (got, extras, _) = read_held(
        &a,
        &b,
        &aid,
        &ThreadCall::Get {
            thread_id: tids[0].clone(),
        },
    );
    assert_eq!(got, vec![one.clone()]);
    assert_eq!(
        got[0].comments[1].agent_person,
        one.comments[1].agent_person
    );
    assert_eq!(extras, one_extras);
    let (got, extras, got_next) = read_held(
        &a,
        &b,
        &aid,
        &ThreadCall::List {
            include_resolved: true,
            cursor: None,
            limit: 1,
        },
    );
    assert_eq!((got, extras, got_next), (page, page_extras, next));
}

#[test]
fn a_store_answers_for_the_threads_it_holds_of_the_named_artifact_alone() {
    let (_d, a, b, aid, tids) = setup();
    let get = |t: &str| ThreadCall::Get {
        thread_id: t.to_string(),
    };
    // Not held yet.
    assert!(matches!(
        b.serve_thread_call(&aid, &get(&tids[0])),
        Err(CoreError::NotFound)
    ));
    moved(&a, &b, &aid);
    assert!(b.serve_thread_call(&aid, &get(&tids[0])).is_ok());
    // Another artifact's thread, held by the same store, through this one.
    let other = artifact(&a, None);
    let t = a
        .create_thread(
            DAEMON,
            &other,
            NewThread {
                author_public_id: None,
                version_n: 1,
                anchor: anchor(),
                author_name: "Alex".into(),
                body: "elsewhere".into(),
                clip: None,
                via_page: false,
            },
        )
        .unwrap();
    b.import_clax(&a.export_clax(&other).unwrap()).unwrap();
    moved(&a, &b, &other);
    assert!(b.serve_thread_call(&other, &get(&t.id)).is_ok());
    assert!(matches!(
        b.serve_thread_call(&aid, &get(&t.id)),
        Err(CoreError::NotFound)
    ));
    assert!(matches!(
        b.serve_thread_call(&aid, &get("t_none")),
        Err(CoreError::NotFound)
    ));
}

/// `write` of `aid`'s threads by `ctx` at their own store `b`, its rows
/// read at the instance `a` (with version 1's for a new thread), each way
/// over the wire as JSON.
fn write(a: &Store, b: &Store, aid: &ArtifactId, write: ThreadWrite) -> Result<WriteDone> {
    let version = matches!(write, ThreadWrite::Create { .. }).then_some(1);
    let call = ThreadWriteCall {
        ctx: DAEMON.clone(),
        rows: a.write_rows(aid, version)?,
        write,
    };
    let call: ThreadWriteCall =
        serde_json::from_str(&serde_json::to_string(&call).unwrap()).unwrap();
    let done = clax_core::content::wait(b.serve_thread_write(aid, call))?;
    Ok(serde_json::from_str(&serde_json::to_string(&done).unwrap()).unwrap())
}

/// The kinds of `aid`'s outbox at `b`, in order, and the instance `a`
/// applies them.
fn take_outbox(a: &Store, b: &Store, aid: &ArtifactId) -> Vec<String> {
    let ops = b.clax_outbox(aid, 100).unwrap();
    a.apply_clax_ops(aid, &ops).unwrap();
    if let Some(last) = ops.last() {
        b.clax_outbox_taken(aid, last.seq).unwrap();
    }
    ops.into_iter().map(|o| o.kind).collect()
}

fn new_thread(body: &str, key: Option<WireKey>) -> ThreadWrite {
    ThreadWrite::Create {
        version_n: 1,
        anchor: Box::new(anchor()),
        author_name: "Sam".into(),
        author_public_id: None,
        body: body.into(),
        clip: None,
        via_page: false,
        hidden: Vec::new(),
        key,
        pick: None,
        live_path: None,
    }
}

#[test]
fn a_new_thread_is_written_at_the_artifacts_own_store_and_the_instance_learns_of_it() {
    let (_d, a, b, aid, _) = setup();
    moved(&a, &b, &aid);
    take_outbox(&a, &b, &aid);
    let done = write(&a, &b, &aid, new_thread("make it red", None)).unwrap();
    let tid = done.thread.unwrap().thread.id;
    assert_eq!(
        b.get_thread(&tid).unwrap().unwrap().comments[0].body,
        "make it red"
    );
    assert!(
        a.get_thread(&tid).unwrap().is_none(),
        "no row at the instance"
    );
    let kinds = take_outbox(&a, &b, &aid);
    assert!(kinds.contains(&"thread.summary".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"audit".to_string()), "{kinds:?}");
    assert_eq!(a.artifact_of_thread(&tid).unwrap(), Some(aid.clone()));
}

#[test]
fn a_new_thread_is_checked_against_the_callers_rows() {
    let (_d, a, b, aid, _) = setup();
    moved(&a, &b, &aid);
    let mut w = new_thread("on a missing file", None);
    if let ThreadWrite::Create { anchor, .. } = &mut w {
        anchor.file = "nope.html".into();
    }
    let e = write(&a, &b, &aid, w).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "invalid_anchor",
                ..
            }
        ),
        "{e:?}"
    );
    // The caller turned Comments off: the write refuses as one store does.
    a.set_comments(DAEMON, &aid, false).unwrap();
    let e = write(&a, &b, &aid, new_thread("off", None)).unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "comments_off",
                ..
            }
        ),
        "{e:?}"
    );
}

#[test]
fn a_keyed_comment_is_made_once_at_the_artifacts_own_store() {
    let (_d, a, b, aid, tids) = setup();
    moved(&a, &b, &aid);
    let key = || {
        Some(WireKey {
            grant: "g1".into(),
            key: "k1".into(),
        })
    };
    let comment = || ThreadWrite::Comment {
        thread_id: tids[0].clone(),
        author_name: "Sam".into(),
        author_public_id: None,
        body: "once".into(),
        via_page: false,
        key: key(),
    };
    let first = write(&a, &b, &aid, comment()).unwrap();
    let made = first.comment.unwrap();
    let again = write(&a, &b, &aid, comment()).unwrap();
    assert!(again.comment.is_none());
    assert_eq!(again.before, Some((tids[0].clone(), made.id.clone())));
    let onces = b
        .get_thread(&tids[0])
        .unwrap()
        .unwrap()
        .comments
        .iter()
        .filter(|c| c.body == "once")
        .count();
    assert_eq!(onces, 1);
    // The key is the artifact's own store's alone.
    let at = |st: &Store| -> i64 {
        st.with_read(|c| Ok(c.query_row("SELECT count(*) FROM comment_keys", [], |r| r.get(0))?))
            .unwrap()
    };
    assert_eq!((at(&a), at(&b)), (0, 1));
}

#[test]
fn an_agents_reply_keeps_its_session_where_the_session_is_not() {
    let (_d, a, b, aid, tids) = setup();
    moved(&a, &b, &aid);
    take_outbox(&a, &b, &aid);
    let session = SessionSnapshot {
        id: "s_elsewhere".into(),
        harness: "codex".into(),
        person: None,
        name: Some("fixer".into()),
        person_name: Some("Alex".into()),
    };
    let done = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Reply {
            thread_id: tids[1].clone(),
            session,
            body: "done".into(),
            take: true,
            addressed: None,
            key: None,
        },
    )
    .unwrap();
    let c = done.comment.unwrap();
    assert_eq!(c.via_harness.as_deref(), Some("codex"));
    assert_eq!(
        c.agent.as_ref().map(|g| g.name.clone()),
        Some("fixer".to_string())
    );
    let side = &done.thread.unwrap().side;
    assert_eq!(side.target_session_id.as_deref(), Some("s_elsewhere"));
    let kinds = take_outbox(&a, &b, &aid);
    assert!(kinds.contains(&"inbox.reply".to_string()), "{kinds:?}");
}

#[test]
fn resolve_reopen_and_delete_are_written_there_and_their_instance_halves_applied_here() {
    let (_d, a, b, aid, tids) = setup();
    moved(&a, &b, &aid);
    take_outbox(&a, &b, &aid);
    let done = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Resolve {
            thread_id: tids[0].clone(),
            by: "viewer:anonymous".into(),
            person: None,
            agent: None,
        },
    )
    .unwrap();
    assert_eq!(done.thread.unwrap().thread.status, "resolved");
    assert_eq!(done.was.unwrap().status, "open");
    let kinds = take_outbox(&a, &b, &aid);
    assert!(kinds.contains(&"thread.resolve".to_string()), "{kinds:?}");
    let status = |st: &Store| -> String {
        st.with_read(|c| {
            Ok(c.query_row(
                "SELECT status FROM thread_summaries WHERE thread_id = ?1",
                rusqlite::params![tids[0]],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    };
    assert_eq!(status(&a), "resolved");
    let done = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Reopen {
            thread_id: tids[0].clone(),
        },
    )
    .unwrap();
    assert_eq!(done.thread.unwrap().thread.status, "open");
    take_outbox(&a, &b, &aid);
    assert_eq!(status(&a), "open");
    let done = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Delete {
            thread_id: tids[0].clone(),
        },
    )
    .unwrap();
    assert!(done.thread.is_none());
    assert!(b.get_thread(&tids[0]).unwrap().is_none());
    let kinds = take_outbox(&a, &b, &aid);
    assert!(kinds.contains(&"thread.delete".to_string()), "{kinds:?}");
    assert_eq!(a.artifact_of_thread(&tids[0]).unwrap(), None);
}

#[test]
fn a_write_names_a_thread_of_its_own_artifact() {
    let (_d, a, b, aid, _) = setup();
    moved(&a, &b, &aid);
    let e = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Reopen {
            thread_id: "t_none".into(),
        },
    )
    .unwrap_err();
    assert!(matches!(e, CoreError::NotFound));
}

/// A live agent session at the instance `a` with an armed watch of its
/// one artifact, so a send reaches it.
fn agent_of(a: &Store) -> String {
    let sid = crate::test_util::session(a, "claude", "watcher");
    let aid: String = a
        .with_read(|c| Ok(c.query_row("SELECT id FROM artifacts", [], |r| r.get(0))?))
        .unwrap();
    a.watch(DAEMON, &sid, &ArtifactId::parse(&aid).unwrap(), true)
        .unwrap();
    sid
}

/// What session `sid` is handed at `st`: each row's thread, comment
/// author and body, in order.
fn handed(st: &Store, sid: &str) -> Vec<(String, String, String, u32)> {
    let q = crate::feedback::TakeFeedback {
        session_id: sid.into(),
        tier: clax_core::feedback::Tier::Wait,
        artifact_id: None,
        include_resends: true,
    };
    st.take_feedback(
        DAEMON,
        &q,
        "http://x",
        &crate::visibility::Visibility::for_session(st, sid).unwrap(),
    )
    .unwrap()
    .items
    .into_iter()
    .map(|i| (i.thread_id, i.author, i.body, i.version))
    .collect()
}

/// A delivery made before a move is handed after it as before: the
/// instance reads the moved thread and its comments from their summary
/// and digests, holding none of their rows.
#[test]
fn a_delivery_made_before_a_move_is_handed_after_it_as_before() {
    let (_d, a, b, aid, tids) = setup();
    let (_d2, a2, _b2, aid2, tids2) = setup();
    let sid = agent_of(&a);
    let sid2 = agent_of(&a2);
    a.send_to_agent(DAEMON, &tids[0]).unwrap();
    a2.send_to_agent(DAEMON, &tids2[0]).unwrap();
    moved(&a, &b, &aid);
    assert!(a.get_thread(&tids[0]).unwrap().is_none(), "no rows here");
    let strip = |v: Vec<(String, String, String, u32)>, tid: &str| -> Vec<(String, String, u32)> {
        v.into_iter()
            .map(|(t, who, body, n)| {
                assert_eq!(t, tid);
                (who, body, n)
            })
            .collect()
    };
    let there = strip(handed(&a2, &sid2), &tids2[0]);
    assert!(!there.is_empty());
    assert_eq!(strip(handed(&a, &sid), &tids[0]), there);
    let _ = aid2;
}

/// A send of a moved thread is made at the instance from its facts, and
/// what it decides of the thread (sent, its target) reaches the thread's
/// own store once.
#[test]
fn a_send_of_a_moved_thread_is_made_here_and_reaches_its_own_store_once() {
    let (_d, a, b, aid, tids) = setup();
    let sid = agent_of(&a);
    moved(&a, &b, &aid);
    a.send_to_agent(DAEMON, &tids[0]).unwrap();
    let bodies: Vec<String> = handed(&a, &sid).into_iter().map(|(_, _, b, _)| b).collect();
    assert_eq!(bodies, ["make it blue", "thanks"]);
    let ops = a.threads_inbound(&aid, 10).unwrap();
    assert!(ops.iter().any(|o| o.kind == "thread.delivery"), "{ops:?}");
    assert!(!b.get_thread(&tids[0]).unwrap().unwrap().sent_to_agent);
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), ops.len());
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 0, "once");
    assert!(b.get_thread(&tids[0]).unwrap().unwrap().sent_to_agent);
}

/// A batch send of a moved thread is made here, delivered from its
/// facts, kept here, and read back on the thread from here.
#[test]
fn a_batch_send_of_a_moved_thread_is_kept_here_and_read_with_it() {
    let (_d, a, b, aid, tids) = setup();
    let sid = agent_of(&a);
    moved(&a, &b, &aid);
    let r = a
        .send_batch(
            DAEMON,
            &aid,
            crate::batches::SendBatch {
                thread_ids: vec![tids[0].clone()],
                note: Some("both".into()),
                sent_by: "Owner".into(),
                sender: "*owner".into(),
                to: None,
            },
        )
        .unwrap();
    assert_eq!(r.sent, [tids[0].clone()]);
    let bodies: Vec<String> = handed(&a, &sid).into_iter().map(|(_, _, b, _)| b).collect();
    assert_eq!(bodies, ["make it blue", "thanks"]);
    let ops = a.threads_inbound(&aid, 10).unwrap();
    b.apply_thread_ops(&aid, &ops).unwrap();
    let (threads, extras, _) = read_held(
        &a,
        &b,
        &aid,
        &ThreadCall::Get {
            thread_id: tids[0].clone(),
        },
    );
    assert!(threads[0].sent_to_agent);
    assert_eq!(extras[0].sends.len(), 1);
    assert_eq!(extras[0].sends[0].note.as_deref(), Some("both"));
}

/// A session hands off a moved thread it owns as at one store: the
/// thread's owner moves to the target, here and, once told, there.
#[test]
fn a_handoff_of_a_moved_thread_moves_its_owner_here_and_there() {
    let (_d, a, b, aid, tids) = setup();
    let from = agent_of(&a);
    let to = crate::test_util::session(&a, "claude", "other");
    a.watch(DAEMON, &to, &aid, true).unwrap();
    moved(&a, &b, &aid);
    a.send_to_named(DAEMON, &tids[0], std::slice::from_ref(&from))
        .unwrap();
    let owner = |st: &Store| st.thread_owner(&tids[0]).unwrap().map(|o| o.session_id);
    assert_eq!(owner(&a), Some(from.clone()));
    a.handoff(DAEMON, &tids[0], &from, Some(&to)).unwrap();
    assert_eq!(owner(&a), Some(to.clone()));
    let ops = a.threads_inbound(&aid, 10).unwrap();
    b.apply_thread_ops(&aid, &ops).unwrap();
    let got: Option<String> = b
        .with_read(|c| {
            Ok(c.query_row(
                "SELECT target_session_id FROM threads WHERE id = ?1",
                [&tids[0]],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(got, Some(to));
}

/// A viewer comment's mentions, made at a moved thread's own store,
/// resolve at the instance, which knows every viewer's name, and reach
/// that store once; the thread's summary then counts the person in it.
#[test]
fn a_comments_mentions_resolve_at_the_instance_and_reach_its_own_store_once() {
    let (_d, a, b, aid, tids) = setup();
    moved(&a, &b, &aid);
    let owner = a.set_owner_name("Alex", true).unwrap();
    let made = write(
        &a,
        &b,
        &aid,
        ThreadWrite::Comment {
            thread_id: tids[0].clone(),
            author_name: "Mia".into(),
            author_public_id: None,
            body: "@alex look".into(),
            via_page: false,
            key: None,
        },
    )
    .unwrap()
    .comment
    .unwrap();
    let mentions = |st: &Store| -> Vec<String> {
        st.with_read(|c| {
            Ok(
                c.prepare("SELECT public_id FROM mentions WHERE comment_id = ?1")?
                    .query_map([&made.id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            )
        })
        .unwrap()
    };
    assert!(mentions(&b).is_empty(), "not resolved there");
    assert!(take_outbox(&a, &b, &aid).contains(&"comment.mentions".to_string()));
    let ops = a.threads_inbound(&aid, 10).unwrap();
    assert!(ops.iter().any(|o| o.kind == "mention.add"), "{ops:?}");
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), ops.len());
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 0, "once");
    assert_eq!(mentions(&b), std::slice::from_ref(&owner.public_id));
    take_outbox(&a, &b, &aid);
    let people: Vec<String> = a
        .with_read(|c| {
            Ok(
                c.prepare("SELECT public_id FROM thread_summary_people WHERE thread_id = ?1")?
                    .query_map([&tids[0]], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?,
            )
        })
        .unwrap();
    assert!(people.contains(&owner.public_id), "{people:?}");
}

/// How many feedback rows the instance `a` holds of comment `cid`.
fn rows_of(a: &Store, cid: &str) -> i64 {
    a.with_read(|c| {
        Ok(c.query_row(
            "SELECT COUNT(*) FROM feedback WHERE comment_id = ?1",
            [cid],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

/// A person's new thread written at its artifact's own store that
/// mentions `@agent` is sent at the instance once, as it applies the
/// write's outbox: the agent is handed it, the thread reads as sent, and
/// the same operations applied again send nothing more.
#[test]
fn a_new_threads_at_agent_is_sent_at_the_instance_once_from_the_outbox() {
    let (_d, a, b, aid, _tids) = setup();
    let sid = agent_of(&a);
    moved(&a, &b, &aid);
    let done = write(&a, &b, &aid, new_thread("@agent look here", None)).unwrap();
    let held = done.thread.unwrap();
    let cid = held.thread.comments[0].id.clone();
    let ops = b.clax_outbox(&aid, 100).unwrap();
    let kinds: Vec<&str> = ops.iter().map(|o| o.kind.as_str()).collect();
    let sends = kinds.iter().position(|k| *k == "comment.sends");
    let summary = kinds.iter().rposition(|k| *k == "thread.summary");
    assert!(sends.is_some() && sends < summary, "{kinds:?}");
    assert_eq!(
        rows_of(&a, &cid),
        0,
        "nothing sent before the instance applies it"
    );
    let (_, touched) = a.apply_clax_ops_touched(&aid, &ops).unwrap();
    assert!(touched.targets.contains(&sid), "{touched:?}");
    assert_eq!(rows_of(&a, &cid), 1);
    assert_eq!(a.apply_clax_ops(&aid, &ops).unwrap(), 0, "once");
    assert_eq!(rows_of(&a, &cid), 1, "sent once");
    assert!(
        a.facts_thread(&held.thread.id)
            .unwrap()
            .unwrap()
            .sent_to_agent
    );
    let bodies: Vec<String> = handed(&a, &sid).into_iter().map(|(_, _, b, _)| b).collect();
    assert_eq!(bodies, ["@agent look here"]);
}

/// A person's comment written at the thread's own store on a thread the
/// instance sent joins it: the instance delivers it from the outbox, and
/// a comment that names no one on a thread never sent sends nothing.
#[test]
fn a_comment_there_on_a_sent_thread_joins_it_at_the_instance() {
    let (_d, a, b, aid, tids) = setup();
    let sid = agent_of(&a);
    moved(&a, &b, &aid);
    a.send_to_agent(DAEMON, &tids[0]).unwrap();
    assert!(!handed(&a, &sid).is_empty());
    let comment = |tid: &str, body: &str| ThreadWrite::Comment {
        thread_id: tid.to_string(),
        author_name: "Mia".into(),
        author_public_id: None,
        body: body.into(),
        via_page: false,
        key: None,
    };
    let footer = write(&a, &b, &aid, comment(&tids[0], "and the footer"))
        .unwrap()
        .comment
        .unwrap();
    assert_eq!(rows_of(&a, &footer.id), 0);
    take_outbox(&a, &b, &aid);
    let joined = rows_of(&a, &footer.id);
    assert!(joined > 0, "joined the sent thread");
    let ops = b.clax_outbox(&aid, 100).unwrap();
    assert!(ops.is_empty(), "taken");
    assert_eq!(rows_of(&a, &footer.id), joined);
    let plain = write(&a, &b, &aid, comment(&tids[1], "a person's note"))
        .unwrap()
        .comment
        .unwrap();
    assert!(take_outbox(&a, &b, &aid).contains(&"comment.sends".to_string()));
    assert_eq!(rows_of(&a, &plain.id), 0, "sent to no one");
    assert!(!a.facts_thread(&tids[1]).unwrap().unwrap().sent_to_agent);
}

/// A resolve made at a thread's own store drops the instance's
/// undelivered rows of it, as a resolve at one store does.
#[test]
fn a_resolve_there_drops_the_undelivered_rows_here() {
    let (_d, a, b, aid, tids) = setup();
    let sid = agent_of(&a);
    a.send_to_agent(DAEMON, &tids[0]).unwrap();
    moved(&a, &b, &aid);
    take_outbox(&a, &b, &aid);
    write(
        &a,
        &b,
        &aid,
        ThreadWrite::Resolve {
            thread_id: tids[0].clone(),
            by: "viewer:anonymous".into(),
            person: None,
            agent: None,
        },
    )
    .unwrap();
    take_outbox(&a, &b, &aid);
    assert!(handed(&a, &sid).is_empty());
}

/// A move's summaries are written in pages, each resuming after the last
/// thread the one before wrote; the forget then writes none again.
#[test]
fn a_moves_summaries_are_written_in_pages_that_resume() {
    let (_d, a, b, aid, tids) = setup();
    a.begin_threads_move(&aid).unwrap();
    let count = |st: &Store| -> i64 {
        st.with_read(
            |c| Ok(c.query_row("SELECT count(*) FROM thread_summaries", [], |r| r.get(0))?),
        )
        .unwrap()
    };
    assert!(!a.summarise_moving(&aid, 1).unwrap(), "one of two");
    assert_eq!(count(&a), 1);
    assert!(a.summarise_moving(&aid, 1).unwrap() || a.summarise_moving(&aid, 1).unwrap());
    assert_eq!(count(&a), 2);
    b.import_threads(&aid, &a.export_threads(&aid).unwrap())
        .unwrap();
    a.forget_threads(&aid).unwrap();
    assert_eq!(count(&a), 2);
    assert_eq!(a.artifact_of_thread(&tids[1]).unwrap(), Some(aid.clone()));
}

/// The session that owns thread `tid` at `st`, by its facts.
fn owner_of(st: &Store, tid: &str) -> Option<String> {
    st.with_read(|c| {
        Ok(c.query_row(
            "SELECT target_session_id FROM thread_facts WHERE id = ?1",
            [tid],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

/// A session that owns a moved thread is counted its owner in the roster
/// at the instance, from the thread's summary, and its end releases the
/// thread as at one store: the summary loses its owner, the release is
/// recorded, and the thread's own store hears of it once.
#[test]
fn a_sessions_end_releases_its_moved_threads_and_the_roster_counts_them() {
    let (_d, a, b, aid, tids) = setup();
    let sid = owner_of(&a, &tids[0]).expect("its replying agent owns it");
    let owned = |st: &Store| {
        st.roster()
            .unwrap()
            .into_iter()
            .find(|r| r.session.id == sid)
            .map(|r| r.threads_owned)
    };
    assert_eq!(owned(&a), Some(1));
    moved(&a, &b, &aid);
    assert_eq!(owned(&a), Some(1), "counted from its summary");
    let ended = a.end_session_touched(DAEMON, &sid).unwrap();
    assert_eq!(ended.released_threads, [tids[0].clone()]);
    assert_eq!(owner_of(&a, &tids[0]), None);
    assert_eq!(owned(&a), Some(0));
    let releases = a
        .events_after(0, 1000)
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == "thread.release" && r.ids.thread.as_deref() == Some(&tids[0]))
        .count();
    assert_eq!(releases, 1);
    assert_eq!(owner_of(&b, &tids[0]), Some(sid.clone()), "not yet handed");
    let ops = a.threads_inbound(&aid, 10).unwrap();
    assert!(ops.iter().any(|o| o.kind == "thread.delivery"), "{ops:?}");
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), ops.len());
    assert_eq!(b.apply_thread_ops(&aid, &ops).unwrap(), 0, "once");
    assert_eq!(owner_of(&b, &tids[0]), None);
}

/// An artifact's delete takes what the instance keeps of its moved
/// threads with it (their summaries, comment digests, ClaxBot follow-ups
/// and what waits for their own store), and nothing of another
/// artifact's.
#[test]
fn an_artifacts_delete_takes_what_the_instance_keeps_of_its_moved_threads() {
    let (_d, a, b, aid, tids) = setup();
    let other = artifact(&a, None);
    let kept = a
        .create_thread(
            DAEMON,
            &other,
            NewThread {
                author_public_id: None,
                version_n: 1,
                anchor: anchor(),
                author_name: "Alex".into(),
                body: "elsewhere".into(),
                clip: None,
                via_page: false,
            },
        )
        .unwrap();
    moved(&a, &b, &aid);
    a.send_to_agent(DAEMON, &tids[0]).unwrap();
    a.with_tx(|tx| {
        for t in [tids[0].as_str(), kept.id.as_str()] {
            tx.execute(
                "INSERT INTO bot_follow_ups (thread_id, person, queued_at) VALUES (?1, '*owner', 'now')",
                [t],
            )?;
        }
        Ok(())
    })
    .unwrap();
    let rows = |sql: &str| -> i64 {
        a.with_read(|c| Ok(c.query_row(sql, [aid.as_str()], |r| r.get(0))?))
            .unwrap()
    };
    let counts = || {
        [
            "SELECT COUNT(*) FROM thread_summaries WHERE artifact_id = ?1",
            "SELECT COUNT(*) FROM comment_digests WHERE thread_id IN
                (SELECT thread_id FROM thread_summaries WHERE artifact_id = ?1)",
            "SELECT COUNT(*) FROM threads_inbound WHERE artifact_id = ?1",
            "SELECT COUNT(*) FROM bot_follow_ups WHERE thread_id NOT IN
                (SELECT id FROM threads) AND ?1 IS NOT NULL",
        ]
        .map(rows)
    };
    assert!(counts().iter().all(|n| *n > 0), "{:?}", counts());
    a.delete_artifact(DAEMON, &aid).unwrap();
    assert_eq!(counts(), [0, 0, 0, 0]);
    assert!(a.facts_thread(&tids[0]).unwrap().is_none());
    assert_eq!(a.follow_ups(&kept.id).unwrap(), ["*owner"]);
    assert!(a.get_thread(&kept.id).unwrap().is_some());
}
