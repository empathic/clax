use super::*;
use crate::packs::fake::{self, hash_of};
use crate::test_util::{DAEMON, store};
use clax_core::publish::{PublishRequest, ValidatedPublish, validate};

/// A publish of `files` (`None` removes one) over `if_version`.
fn publish(files: &[(&str, Option<&str>)], if_version: Option<u32>) -> ValidatedPublish {
    let files: serde_json::Map<String, Value> = files
        .iter()
        .map(|(p, t)| {
            let v = t.map_or(Value::Null, |t| json!({"content": t, "encoding": "utf8"}));
            (p.to_string(), v)
        })
        .collect();
    let req: PublishRequest = serde_json::from_value(json!({
        "title": "Board", "files": files, "if_version": if_version,
    }))
    .unwrap();
    validate(req).unwrap()
}

const BOARD: &str = r#"{"bot": {"packs": ["board"]}}"#;
const BOTH: &str = r#"{"bot": {"packs": ["board", "cards"]}}"#;

/// `pack.json` of version `v` of a pack: its hash changes with `v`.
fn manifest(v: u32) -> String {
    format!(r#"{{"clax_pack": "1.0", "data": {v}}}"#)
}

fn hash(name: &str, v: u32) -> String {
    hash_of(name, manifest(v).as_bytes())
}

/// A clax listing `board` at manifest version `v`: created, or published
/// over `if_version`.
fn board_files(v: u32) -> Vec<(&'static str, Option<String>)> {
    vec![
        ("index.html", Some(format!("<p>{v}"))),
        ("clax.json", Some(BOARD.to_string())),
        ("packs/board/pack.json", Some(manifest(v))),
        (
            "packs/board/surface.d.ts",
            Some(format!("declare const board: {{}}; // {v}")),
        ),
    ]
}

fn put(
    st: &Store,
    id: Option<&ArtifactId>,
    files: &[(&str, Option<String>)],
    if_version: Option<u32>,
) -> ArtifactId {
    let files: Vec<(&str, Option<&str>)> = files.iter().map(|(p, t)| (*p, t.as_deref())).collect();
    let p = publish(&files, if_version);
    match id {
        None => ArtifactId::parse(&st.create_artifact(DAEMON, p, None).unwrap().0.id).unwrap(),
        Some(id) => {
            st.publish_version(DAEMON, id, p, None).unwrap();
            id.clone()
        }
    }
}

fn approval(name: &str, hash: &str, version: u32, deps: Vec<Dep>) -> NewApproval {
    NewApproval {
        name: name.into(),
        hash: hash.into(),
        version,
        needs: json!({}),
        deps,
        thread_ops: vec![format!("{name}.cards")],
        by: "owner".into(),
        texts: BTreeMap::from([("pack.json".to_string(), "{}".to_string())]),
    }
}

fn state(st: &Store, id: &ArtifactId, name: &str, hash: &str) -> HashState {
    st.pack_state(id, name, hash).unwrap()
}

fn in_force(st: &Store, id: &ArtifactId) -> Vec<(String, String)> {
    st.packs_in_force(id)
        .unwrap()
        .into_iter()
        .map(|p| (p.name, p.hash))
        .collect()
}

fn approvals_by(st: &Store, id: &ArtifactId) -> Vec<(String, String, String)> {
    st.pack_approvals(id)
        .unwrap()
        .into_iter()
        .map(|a| (a.name, a.hash, a.by))
        .collect()
}

#[test]
fn a_pack_is_in_force_once_its_version_is_published_and_keeps_its_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    assert_eq!(state(&st, &id, "board", &h1), HashState::InForce);
    assert_eq!(in_force(&st, &id), [("board".to_string(), h1.clone())]);
    let p = &st.packs_in_force(&id).unwrap()[0];
    assert_eq!((p.version, p.data), (1, 1));
    assert_eq!(p.thread_ops, ["board.cards"], "what the check read of it");
    assert_eq!(st.in_force_data(&id, "board").unwrap(), Some(1));
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    let texts = st.pack_text(&h1).unwrap().unwrap();
    assert_eq!(texts.files["pack.json"], manifest(1));
    assert_eq!(
        approvals_by(&st, &id),
        [("board".to_string(), h1.clone(), "clax".to_string())],
        "kept by Clax with the version, no person's"
    );
}

#[test]
fn an_approval_is_refused_unless_it_names_the_current_versions_hash() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    put(&st, Some(&id), &board_files(2), Some(1));
    let stale = |a: NewApproval| {
        let e = st.approve_pack(DAEMON, &id, &a).unwrap_err();
        assert!(matches!(e, CoreError::StaleVersion { current: 2 }), "{e:?}");
    };
    // The older version, or the older hash at the current version.
    stale(approval("board", &hash("board", 2), 1, vec![]));
    stale(approval("board", &hash("board", 1), 2, vec![]));
    stale(approval("notes", &hash("notes", 2), 2, vec![]));
    let mut nobody = approval("board", &hash("board", 2), 2, vec![]);
    nobody.by = String::new();
    assert!(matches!(
        st.approve_pack(DAEMON, &id, &nobody),
        Err(CoreError::Invalid {
            code: "invalid_args",
            ..
        })
    ));
    assert!(
        approvals_by(&st, &id).iter().all(|(_, _, by)| by == "clax"),
        "no refused approval is written"
    );
}

#[test]
fn a_changed_pack_is_in_force_with_its_version_and_the_older_hash_only_serves() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    // An unchanged pack republished: the same hash, still in force.
    let mut same = board_files(1);
    same[0].1 = Some("<p>again".into());
    put(&st, Some(&id), &same, Some(1));
    assert_eq!(state(&st, &id, "board", &h1), HashState::InForce);
    // A changed pack: in force with its version, no approval asked; the
    // older hash serves the runs pinned to it, and no new run binds it.
    put(&st, Some(&id), &board_files(2), Some(2));
    assert_eq!(state(&st, &id, "board", &h2), HashState::InForce);
    assert_eq!(in_force(&st, &id), [("board".to_string(), h2.clone())]);
    assert_eq!(st.packs_in_force(&id).unwrap()[0].version, 3);
    assert_eq!(state(&st, &id, "board", &h1), HashState::Serving);
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    assert!(st.pack_text(&h1).unwrap().is_some(), "kept for its runs");
    // A hash no version carried is neither.
    let other = hash("board", 9);
    assert_eq!(state(&st, &id, "board", &other), HashState::Waiting);
    assert!(!st.pack_callable(&id, "board", &other).unwrap());
    // A version that drops the pack: nothing in force, what was kept stays.
    put(
        &st,
        Some(&id),
        &[("index.html", Some("<p>none".into())), ("clax.json", None)],
        Some(3),
    );
    assert!(in_force(&st, &id).is_empty());
    assert_eq!(state(&st, &id, "board", &h2), HashState::Serving);
    assert_eq!(st.pack_approvals(&id).unwrap().len(), 2);
}

#[test]
fn a_withdrawal_changes_no_hashs_state() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    put(&st, Some(&id), &board_files(2), Some(1));
    let mut gone = st.withdraw_pack(DAEMON, &id, "board", "owner").unwrap();
    gone.sort();
    let mut want = vec![h1.clone(), h2.clone()];
    want.sort();
    assert_eq!(gone, want);
    assert_eq!(state(&st, &id, "board", &h2), HashState::InForce);
    assert_eq!(state(&st, &id, "board", &h1), HashState::Serving);
    for h in [&h1, &h2] {
        assert!(st.pack_callable(&id, "board", h).unwrap());
    }
    // The next version keeps its packs again, whoever withdrew them.
    let mut again = board_files(2);
    again[0].1 = Some("<p>again".into());
    put(&st, Some(&id), &again, Some(2));
    let w = st.pack_approvals(&id).unwrap();
    let row = w.iter().find(|a| a.hash == h2).unwrap();
    assert_eq!((row.withdrawn_at.as_deref(), row.version), (None, 3));
}

#[test]
fn a_pack_is_in_force_only_while_the_packs_it_depends_on_are_at_its_hash_of_them() {
    let (_d, st) = store();
    fake::accept(&st);
    let mut files = board_files(1);
    files[1].1 = Some(BOTH.into());
    files.push(("packs/cards/pack.json", Some(manifest(7))));
    let id = put(&st, None, &files, None);
    let hb = hash("board", 1);
    assert_eq!(in_force(&st, &id).len(), 2);
    // What the hash depends on names another hash of cards than the
    // version carries.
    let dep = vec![Dep {
        name: "cards".into(),
        hash: hash("cards", 9),
    }];
    st.approve_pack(DAEMON, &id, &approval("board", &hb, 1, dep))
        .unwrap();
    assert_eq!(
        in_force(&st, &id),
        [("cards".to_string(), hash("cards", 7))],
        "board depends on a cards the version does not carry"
    );
}

#[test]
fn a_draft_has_no_pack_in_force_and_a_fork_has_its_own_at_once() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    let files: Vec<(&str, Option<String>)> = board_files(1);
    let files: Vec<(&str, Option<&str>)> = files.iter().map(|(p, t)| (*p, t.as_deref())).collect();
    let draft = st
        .create_draft(DAEMON, Some(&id), publish(&files, None))
        .unwrap();
    let did = ArtifactId::parse(&draft.artifact.id).unwrap();
    assert!(in_force(&st, &did).is_empty(), "a draft is held to its app");
    assert!(matches!(
        st.approve_pack(DAEMON, &did, &approval("board", &h1, 1, vec![])),
        Err(CoreError::Invalid { code: "draft", .. })
    ));
    let (fork, _) = st.fork_artifact(DAEMON, &id, None, None, None).unwrap();
    let fork = ArtifactId::parse(&fork.id).unwrap();
    assert_eq!(state(&st, &fork, "board", &h1), HashState::InForce);
    assert_eq!(in_force(&st, &fork), [("board".to_string(), h1.clone())]);
    assert_eq!(
        approvals_by(&st, &fork),
        [("board".to_string(), h1, "clax".to_string())]
    );
}

#[test]
fn deleting_the_clax_removes_its_approvals_and_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.delete_artifact(DAEMON, &id).unwrap();
    assert!(!st.pack_callable(&id, "board", &h1).unwrap());
    assert!(
        st.pack_text(&h1).unwrap().is_none(),
        "no approval names the hash"
    );
    let rows: i64 = st
        .with_read(|c| {
            Ok(c.query_row(
                "SELECT (SELECT COUNT(*) FROM pack_approvals) + (SELECT COUNT(*) FROM pack_versions)",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn a_hashs_texts_stay_while_another_clax_carries_it() {
    let (_d, st) = store();
    fake::accept(&st);
    let a = put(&st, None, &board_files(1), None);
    let _b = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.delete_artifact(DAEMON, &a).unwrap();
    assert!(st.pack_text(&h1).unwrap().is_some());
}

#[test]
fn a_serving_hash_may_not_write_once_the_stored_shape_moved_on() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    assert_eq!(st.pack_unwritable(&id, "board", &h1, 1).unwrap(), None);
    // The newer hash in force writes data version 1 (the fake check's):
    // a run pinned to the older one with data 0 may still read and call,
    // and not write (reference 9.4); one whose data is the same may.
    put(&st, Some(&id), &board_files(2), Some(1));
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    let why = st.pack_unwritable(&id, "board", &h1, 0).unwrap().unwrap();
    assert!(why.starts_with("pack_data_changed: "), "{why}");
    assert_eq!(st.pack_unwritable(&id, "board", &h1, 1).unwrap(), None);
    assert_eq!(st.pack_unwritable(&id, "board", &h2, 1).unwrap(), None);
    // A hash no version of the clax carried may not.
    let why = st
        .pack_unwritable(&id, "board", &hash("board", 9), 1)
        .unwrap()
        .unwrap();
    assert!(why.contains("no longer the clax's"), "{why}");
}

#[test]
fn a_version_recorded_before_packs_were_kept_comes_into_force_once_kept() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    // As a home whose version was recorded before: nothing kept of it.
    st.with_tx(|tx| {
        tx.execute("DELETE FROM pack_approvals", [])?;
        Ok(())
    })
    .unwrap();
    // In force already, by its version; with nothing to bind until kept.
    assert_eq!(state(&st, &id, "board", &h1), HashState::InForce);
    assert!(st.packs_in_force(&id).unwrap()[0].thread_ops.is_empty());
    assert_eq!(st.packs_unkept().unwrap(), [(id.clone(), 1)]);
    let brought = PackBrought {
        name: "board".into(),
        needs: json!({}),
        deps: BTreeMap::new(),
        thread_ops: vec!["board.cards".into()],
        texts: BTreeMap::from([("pack.json".to_string(), manifest(1))]),
    };
    // Kept only at the version it was read of.
    st.keep_brought(&id, 2, std::slice::from_ref(&brought))
        .unwrap();
    assert_eq!(st.packs_unkept().unwrap(), [(id.clone(), 1)]);
    st.keep_brought(&id, 1, &[brought]).unwrap();
    assert!(st.packs_unkept().unwrap().is_empty());
    assert_eq!(
        st.packs_in_force(&id).unwrap()[0].thread_ops,
        ["board.cards"]
    );
    assert!(st.pack_text(&h1).unwrap().is_some());
}
