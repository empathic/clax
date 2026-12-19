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
    let t1 = a.create_thread(DAEMON, &aid, thread("make it blue")).unwrap();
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
    let t2 = a.create_thread(DAEMON, &aid, thread("and the title")).unwrap();
    a.resolve_thread(DAEMON, &t2.id, "viewer:anonymous").unwrap();
    let (db, b) = store();
    b.import_clax(&a.export_clax(&aid).unwrap()).unwrap();
    ((da, db), a, b, aid, vec![t1.id, t2.id])
}

/// Moves `aid`'s threads from `a` to `b`.
fn moved(a: &Store, b: &Store, aid: &ArtifactId) {
    a.fence_threads(aid).unwrap();
    b.import_threads(aid, &a.export_threads(aid).unwrap())
        .unwrap();
    a.forget_threads(aid).unwrap();
}

/// What a view of `threads` reads, at one store.
fn read_here(st: &Store, threads: &[Thread]) -> Vec<ThreadExtras> {
    st.thread_extras(threads, false).unwrap()
}

/// What the instance `a` reads of `call` answered by `b`.
fn read_held(a: &Store, b: &Store, aid: &ArtifactId, call: &ThreadCall) -> (Vec<Thread>, Vec<ThreadExtras>, Option<String>) {
    let held = b.serve_thread_call(aid, call).unwrap();
    // Over the wire, as JSON.
    let held: HeldThreads =
        serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();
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
    assert!(a.get_thread(&tids[0]).unwrap().is_none(), "the instance holds none");

    let (got, extras, _) = read_held(
        &a,
        &b,
        &aid,
        &ThreadCall::Get {
            thread_id: tids[0].clone(),
        },
    );
    assert_eq!(got, vec![one.clone()]);
    assert_eq!(got[0].comments[1].agent_person, one.comments[1].agent_person);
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
