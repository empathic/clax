use super::*;
use crate::packs::fake::{self, hash_of};
use crate::test_util::{DAEMON, store};
use clax_core::publish::{PublishRequest, ValidatedPublish, validate};
use serde_json::{Value, json};

/// A publish of `files` (`None` removes one) over `if_version`.
fn publish(files: &[(&str, Option<&str>)], if_version: Option<u32>) -> ValidatedPublish {
    let files: serde_json::Map<String, Value> = files
        .iter()
        .map(|(p, t)| {
            let v = t.map_or(Value::Null, |t| json!({"content": t, "encoding": "utf8"}));
            (p.to_string(), v)
        })
        .collect();
    // Every new version declares its root contract: in the `clax.json`
    // it writes, or as the publish's argument.
    let mut files = files;
    let written = match files.get_mut("clax.json") {
        Some(Value::Object(f)) => {
            let text = f["content"].as_str().unwrap_or_default();
            if let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(text)
                && !m.contains_key("contract")
            {
                m.insert("contract".into(), json!("clax@1.0"));
                f.insert("content".into(), json!(Value::Object(m).to_string()));
            }
            true
        }
        _ => false,
    };
    let contract = (!written).then_some("clax@1.0");
    let req: PublishRequest = serde_json::from_value(json!({
        "title": "Board", "files": files, "if_version": if_version, "contract": contract,
    }))
    .unwrap();
    validate(req).unwrap()
}

const BOARD: &str = r#"{"contract": "clax@1.0", "packs": ["board"]}"#;
const BOTH: &str = r#"{"contract": "clax@1.0", "packs": ["board", "cards"]}"#;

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

fn current(st: &Store, id: &ArtifactId) -> Vec<(String, String)> {
    st.current_packs(id)
        .unwrap()
        .into_iter()
        .map(|p| (p.name, p.hash))
        .collect()
}

#[test]
fn a_published_pack_is_its_versions_with_what_a_run_needs_and_its_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    assert_eq!(current(&st, &id), [("board".to_string(), h1.clone())]);
    let p = &st.current_packs(&id).unwrap()[0];
    assert_eq!((p.version, p.data), (1, 1));
    assert_eq!(p.operations, ["board.cards"], "what the check read of it");
    assert!(p.deps.is_empty());
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    let texts = st.pack_text(&h1).unwrap().unwrap();
    assert_eq!(texts.files["pack.json"], manifest(1));
    assert_eq!(st.pack_at(&id, "board", &h1).unwrap().unwrap(), *p);
}

#[test]
fn a_new_version_binds_its_own_pack_and_a_pinned_hash_stays_callable() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    // The same pack republished: the same hash.
    let mut same = board_files(1);
    same[0].1 = Some("<p>again".into());
    put(&st, Some(&id), &same, Some(1));
    assert_eq!(current(&st, &id), [("board".to_string(), h1.clone())]);
    assert_eq!(st.pack_at(&id, "board", &h1).unwrap().unwrap().version, 2);
    // A changed pack: the new version's hash is what a new run binds; a
    // run that started with the older hash may still call it.
    put(&st, Some(&id), &board_files(2), Some(2));
    assert_eq!(current(&st, &id), [("board".to_string(), h2.clone())]);
    assert_eq!(st.current_packs(&id).unwrap()[0].version, 3);
    assert!(st.pack_callable(&id, "board", &h1).unwrap());
    assert!(st.pack_text(&h1).unwrap().is_some());
    // A hash no version carried may not be called.
    let other = hash("board", 9);
    assert!(!st.pack_callable(&id, "board", &other).unwrap());
    assert_eq!(st.pack_at(&id, "board", &other).unwrap(), None);
    // A version that drops the pack: none is current.
    put(
        &st,
        Some(&id),
        &[("index.html", Some("<p>none".into())), ("clax.json", None)],
        Some(3),
    );
    assert!(current(&st, &id).is_empty());
    assert!(st.pack_callable(&id, "board", &h2).unwrap());
}

#[test]
fn a_draft_binds_no_pack_and_a_fork_has_its_own() {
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
    assert!(current(&st, &did).is_empty(), "a draft is held to its app");
    let (fork, _) = st.fork_artifact(DAEMON, &id, None, None, None).unwrap();
    let fork = ArtifactId::parse(&fork.id).unwrap();
    assert_eq!(current(&st, &fork), [("board".to_string(), h1)]);
}

#[test]
fn deleting_the_clax_removes_its_packs_and_their_texts() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    st.delete_artifact(DAEMON, &id).unwrap();
    assert!(!st.pack_callable(&id, "board", &h1).unwrap());
    assert!(
        st.pack_text(&h1).unwrap().is_none(),
        "no version carries the hash"
    );
    let rows: i64 = st
        .with_read(|c| {
            Ok(c.query_row(
                "SELECT (SELECT COUNT(*) FROM pack_texts) + (SELECT COUNT(*) FROM pack_versions)",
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
fn a_pinned_hash_may_not_write_once_the_stored_shape_moved_on() {
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let (h1, h2) = (hash("board", 1), hash("board", 2));
    assert_eq!(st.pack_unwritable(&id, "board", &h1, 1).unwrap(), None);
    // The newer hash writes data version 1 (the fake check's): a run
    // pinned to the older one with data 0 may still read and call, and not
    // write (reference 9.4); one whose data is the same may.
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
    assert!(why.starts_with("no version of this clax carries"), "{why}");
}

#[test]
fn both_packs_of_a_version_are_bound_together() {
    let (_d, st) = store();
    fake::accept(&st);
    let mut files = board_files(1);
    files[1].1 = Some(BOTH.into());
    files.push(("packs/cards/pack.json", Some(manifest(7))));
    let id = put(&st, None, &files, None);
    assert_eq!(
        current(&st, &id),
        [
            ("board".to_string(), hash("board", 1)),
            ("cards".to_string(), hash("cards", 7))
        ]
    );
}

/// A run pins a pack's hash for as long as it has not ended, a parked
/// run included: each unended status counts, an ended one does not.
#[test]
fn every_unended_run_counts_as_pinning_its_packs() {
    use crate::bot_runs::{NewRun, RequestKind};
    use crate::credits::KeySource;
    let (_d, st) = store();
    fake::accept(&st);
    let id = put(&st, None, &board_files(1), None);
    let h1 = hash("board", 1);
    let run = st
        .create_run(
            DAEMON,
            NewRun {
                artifact_id: id.to_string(),
                person: crate::roles::OWNER.into(),
                request: RequestKind::Thread,
                thread_ids: vec!["t1".into()],
                model: "claude-sonnet-5-5".into(),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let bindings = json!([{"pack": {"artifact": id.as_str(), "name": "board", "hash": h1}}]);
    let pinned = |status: &str| {
        st.with_write(|c| {
            c.execute(
                "UPDATE bot_runs SET status = ?2, bindings_json = ?3 WHERE id = ?1",
                params![run.id, status, bindings.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
        st.pinned_packs(&id)
            .unwrap()
            .get(&("board".to_string(), h1.clone()))
            .copied()
            .unwrap_or(0)
    };
    for status in ["queued", "running", "stopping", "parked"] {
        assert_eq!(pinned(status), 1, "a {status} run");
    }
    assert_eq!(pinned("finished"), 0, "an ended run");
}
