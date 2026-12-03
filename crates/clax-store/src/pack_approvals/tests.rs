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

#[test]
fn a_first_approval_is_in_force_and_keeps_its_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    assert_eq!(state(&st, &id, "board", &h1), HashState::Waiting);
    assert!(in_force(&st, &id).is_empty());
    let a = st
        .approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
    assert_eq!((a.version, a.data, a.by.as_str()), (1, 1, "owner"));
    assert_eq!(state(&st, &id, "board", &h1), HashState::InForce);
    assert_eq!(in_force(&st, &id), [("board".to_string(), h1.clone())]);
    assert_eq!(st.in_force_data(&id, "board").unwrap(), Some(1));
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    let texts = st.pack_text(&h1).unwrap().unwrap();
    assert_eq!(texts.files["pack.json"], "{}");
    // Recorded with its author.
    let rec = st
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.kind == "artifact.update")
        .unwrap();
    let body: Value = serde_json::from_str(&rec.body).unwrap();
    assert_eq!(body["fields"]["pack_approval"]["hash"], json!(h1));
    assert_eq!(body["fields"]["pack_approval"]["by"], "owner");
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
    assert!(st.pack_approvals(&id).unwrap().is_empty());
}

#[test]
fn a_new_hash_waits_and_the_approved_one_stays_in_force_until_it_is_approved() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    st.approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
    // An unchanged pack republished: the same hash, still in force.
    let mut same = board_files(1);
    same[0].1 = Some("<p>again".into());
    put(&st, Some(&id), &same, Some(1));
    assert_eq!(state(&st, &id, "board", &h1), HashState::InForce);
    // A changed pack: its hash waits, the approved one stays in force.
    put(&st, Some(&id), &board_files(2), Some(2));
    assert_eq!(state(&st, &id, "board", &h2), HashState::Waiting);
    assert_eq!(in_force(&st, &id), [("board".to_string(), h1.clone())]);
    // Approving it moves the older one to serving: a run pinned to it may
    // still call it.
    st.approve_pack(DAEMON, &id, &approval("board", &h2, 3, vec![]))
        .unwrap();
    assert_eq!(state(&st, &id, "board", &h2), HashState::InForce);
    assert_eq!(state(&st, &id, "board", &h1), HashState::Serving);
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    // A version that drops the pack: nothing in force, approvals kept.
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
fn withdrawing_withdraws_every_hash_and_approving_again_clears_one() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    st.approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
    put(&st, Some(&id), &board_files(2), Some(1));
    st.approve_pack(DAEMON, &id, &approval("board", &h2, 2, vec![]))
        .unwrap();
    let mut gone = st.withdraw_pack(DAEMON, &id, "board", "owner").unwrap();
    gone.sort();
    let mut want = vec![h1.clone(), h2.clone()];
    want.sort();
    assert_eq!(gone, want);
    for h in [&h1, &h2] {
        assert_eq!(state(&st, &id, "board", h), HashState::Withdrawn);
        assert!(!st.pack_callable(&id, "board", h).unwrap());
    }
    assert!(in_force(&st, &id).is_empty());
    assert!(
        st.withdraw_pack(DAEMON, &id, "board", "owner")
            .unwrap()
            .is_empty()
    );
    let w = st.pack_approvals(&id).unwrap();
    assert!(w.iter().all(|a| a.withdrawn_by.as_deref() == Some("owner")));
    // Approved again: that hash alone.
    st.approve_pack(DAEMON, &id, &approval("board", &h2, 2, vec![]))
        .unwrap();
    assert_eq!(state(&st, &id, "board", &h2), HashState::InForce);
    assert_eq!(state(&st, &id, "board", &h1), HashState::Withdrawn);
}

#[test]
fn a_pack_is_in_force_only_while_the_packs_it_depends_on_are() {
    let (_d, st) = store();
    fake::accept(&st);
    let mut files = board_files(1);
    files[1].1 = Some(BOTH.into());
    files.push(("packs/cards/pack.json", Some(manifest(7))));
    let id = put(&st, None, &files, None);
    let (hb, hc) = (hash("board", 1), hash("cards", 7));
    let dep = vec![Dep {
        name: "cards".into(),
        hash: hc.clone(),
    }];
    st.approve_pack(DAEMON, &id, &approval("board", &hb, 1, dep))
        .unwrap();
    assert_eq!(
        state(&st, &id, "board", &hb),
        HashState::Serving,
        "cards waits"
    );
    assert!(in_force(&st, &id).is_empty());
    st.approve_pack(DAEMON, &id, &approval("cards", &hc, 1, vec![]))
        .unwrap();
    assert_eq!(in_force(&st, &id).len(), 2);
    st.withdraw_pack(DAEMON, &id, "cards", "owner").unwrap();
    assert!(
        in_force(&st, &id).is_empty(),
        "withdrawing cards takes board out"
    );
}

#[test]
fn a_draft_is_never_approved_and_a_fork_starts_with_none() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
    let files: Vec<(&str, Option<String>)> = board_files(1);
    let files: Vec<(&str, Option<&str>)> = files.iter().map(|(p, t)| (*p, t.as_deref())).collect();
    let draft = st
        .create_draft(DAEMON, Some(&id), publish(&files, None))
        .unwrap();
    let did = ArtifactId::parse(&draft.artifact.id).unwrap();
    assert!(matches!(
        st.approve_pack(DAEMON, &did, &approval("board", &h1, 1, vec![])),
        Err(CoreError::Invalid { code: "draft", .. })
    ));
    let (fork, _) = st.fork_artifact(DAEMON, &id, None, None, None).unwrap();
    let fork = ArtifactId::parse(&fork.id).unwrap();
    assert!(st.pack_approvals(&fork).unwrap().is_empty());
    assert_eq!(state(&st, &fork, "board", &h1), HashState::Waiting);
    assert!(in_force(&st, &fork).is_empty());
}

#[test]
fn deleting_the_clax_removes_its_approvals_and_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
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
fn a_hashs_texts_stay_while_another_clax_approves_it() {
    let (_d, st) = store();
    fake::accept(&st);
    let a = put(&st, None, &board_files(1), None);
    let b = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.approve_pack(DAEMON, &a, &approval("board", &h1, 1, vec![]))
        .unwrap();
    st.approve_pack(DAEMON, &b, &approval("board", &h1, 1, vec![]))
        .unwrap();
    st.delete_artifact(DAEMON, &a).unwrap();
    assert!(st.pack_text(&h1).unwrap().is_some());
}

#[test]
fn a_serving_hash_may_not_write_once_the_stored_shape_moved_on() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    st.approve_pack(DAEMON, &id, &approval("board", &h1, 1, vec![]))
        .unwrap();
    assert_eq!(st.pack_unwritable(&id, "board", &h1, 1).unwrap(), None);
    // The newer hash in force writes data version 1 (the fake check's):
    // a run pinned to the older one with data 0 may still read and call,
    // and not write (reference 9.4); one whose data is the same may.
    put(&st, Some(&id), &board_files(2), Some(1));
    st.approve_pack(DAEMON, &id, &approval("board", &h2, 2, vec![]))
        .unwrap();
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    let why = st.pack_unwritable(&id, "board", &h1, 0).unwrap().unwrap();
    assert!(why.starts_with("pack_data_changed: "), "{why}");
    assert_eq!(st.pack_unwritable(&id, "board", &h1, 1).unwrap(), None);
    assert_eq!(st.pack_unwritable(&id, "board", &h2, 1).unwrap(), None);
    // Withdrawn, neither may.
    st.withdraw_pack(DAEMON, &id, "board", "owner").unwrap();
    let why = st.pack_unwritable(&id, "board", &h2, 1).unwrap().unwrap();
    assert!(why.contains("withdrawn"), "{why}");
}
