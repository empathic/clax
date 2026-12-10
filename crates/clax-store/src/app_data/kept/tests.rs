//! The kept state's tests: commits, their pins, versions, idempotency and
//! quota, the name rules, reads and summaries, the wire, and what the
//! documents' operations never show of it.

use super::super::shim::Docs;
use super::super::*;
use super::*;
use crate::docs::{BatchOp, BatchWrite, DocQuery, Pin};
use crate::test_util::{DAEMON, artifact_with_caps, store};
use clax_core::ArtifactId;
use clax_core::db::{Caller, Level, MAX_PATH_BYTES, MAX_SEGMENTS, Rules};
use clax_core::working::ManualClock;
use serde_json::json;

/// A store of its own on a stopped clock, with its clock.
fn fresh() -> (tempfile::TempDir, AppData, Arc<ManualClock>) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at("2026-11-01T10:00:00Z"));
    let ad = AppData::open(&dir.path().join("a.db"), clock.clone()).unwrap();
    (dir, ad, clock)
}

fn ctx() -> WriteCtx {
    WriteCtx::of(DAEMON)
}

fn daemon() -> AuditEnv {
    AuditEnv::of(DAEMON)
}

fn set(part: &str, pin: KeptPin, json: &str) -> KeptWrite {
    KeptWrite {
        part: part.into(),
        pin,
        value: Some(json.into()),
    }
}

fn del(part: &str, pin: KeptPin) -> KeptWrite {
    KeptWrite {
        part: part.into(),
        pin,
        value: None,
    }
}

fn owner() -> Caller {
    Caller::new(Level::Owner, None)
}

fn lww() -> Pin {
    Pin {
        if_version: None,
        lww: true,
    }
}

/// `(part, version, json)` of each part read.
fn parts(ad: &AppData, name: &str) -> Vec<(String, u64, String)> {
    ad.kept_read(name, None)
        .unwrap()
        .into_iter()
        .map(|p| (p.part, p.version, p.json))
        .collect()
}

/// The failed write's index, part, and inner error of a commit's error.
fn failed(e: CoreError) -> (usize, String, CoreError) {
    match e {
        CoreError::InBatch { op, path, error } => (op, path, *error),
        other => panic!("not a write's failure: {other:?}"),
    }
}

#[test]
fn a_commit_lands_whole_or_not_at_all() {
    let (_d, ad, _c) = fresh();
    let w = ad
        .kept_commit(
            &ctx(),
            "runs/r1",
            vec![
                set("a", KeptPin::Absent, r#"{"value":1}"#),
                set("b", KeptPin::Absent, r#"{"value":2}"#),
            ],
        )
        .unwrap();
    assert_eq!(
        w,
        vec![
            KeptWritten {
                part: "a".into(),
                version: Some(1)
            },
            KeptWritten {
                part: "b".into(),
                version: Some(2)
            },
        ]
    );
    let before = parts(&ad, "runs/r1");
    let seq = ad.doc_seq().unwrap();
    // The first write's pin holds, the second's does not: nothing lands.
    let (op, part, error) = failed(
        ad.kept_commit(
            &ctx(),
            "runs/r1",
            vec![
                set("a", KeptPin::At(1), r#"{"value":10}"#),
                set("b", KeptPin::At(1), r#"{"value":20}"#),
                set("c", KeptPin::Absent, r#"{"value":30}"#),
            ],
        )
        .unwrap_err(),
    );
    assert_eq!((op, part.as_str()), (1, "b"));
    assert!(
        matches!(&error, CoreError::DocConflict { path, current: Some(2) } if path == "b"),
        "{error:?}"
    );
    assert_eq!(parts(&ad, "runs/r1"), before, "nothing was written");
    assert_eq!(ad.doc_seq().unwrap(), seq, "no version was taken");
    // A pin on a part that does not exist names it as absent; a part
    // pinned absent that exists names its version.
    let (_, part, error) = failed(
        ad.kept_commit(&ctx(), "runs/r1", vec![set("z", KeptPin::At(1), "1")])
            .unwrap_err(),
    );
    assert!(matches!(error, CoreError::DocConflict { current: None, .. }) && part == "z");
    let (_, _, error) = failed(
        ad.kept_commit(&ctx(), "runs/r1", vec![set("a", KeptPin::Absent, "1")])
            .unwrap_err(),
    );
    assert!(matches!(
        error,
        CoreError::DocConflict {
            current: Some(1),
            ..
        }
    ));
    // Pins that hold: a set and a delete land together.
    let w = ad
        .kept_commit(
            &ctx(),
            "runs/r1",
            vec![set("a", KeptPin::At(1), "10"), del("b", KeptPin::At(2))],
        )
        .unwrap();
    assert_eq!(
        w,
        vec![
            KeptWritten {
                part: "a".into(),
                version: Some(3)
            },
            KeptWritten {
                part: "b".into(),
                version: None
            },
        ]
    );
    assert_eq!(parts(&ad, "runs/r1"), vec![("a".into(), 3, "10".into())]);
}

#[test]
fn deleting_an_absent_part_pinned_absent_changes_nothing() {
    let (_d, ad, _c) = fresh();
    let w = ad
        .kept_commit(&ctx(), "s", vec![del("gone", KeptPin::Absent)])
        .unwrap();
    assert_eq!(
        w,
        vec![KeptWritten {
            part: "gone".into(),
            version: None
        }]
    );
    assert_eq!(ad.doc_seq().unwrap(), 0);
    assert!(ad.kept_states().unwrap().is_empty());
}

#[test]
fn versions_come_from_the_documents_sequence() {
    let (_d, ad, _c) = fresh();
    let rules = Rules::default();
    let doc = ad
        .doc_set(&ctx(), &rules, "t/a", json!({}), lww(), &owner())
        .unwrap();
    assert_eq!(doc.doc.unwrap().version, 1);
    let w = ad
        .kept_commit(&ctx(), "s", vec![set("p", KeptPin::Absent, "1")])
        .unwrap();
    assert_eq!(w[0].version, Some(2), "above the document's version");
    let doc = ad
        .doc_set(&ctx(), &rules, "t/b", json!({}), lww(), &owner())
        .unwrap();
    assert_eq!(
        doc.doc.unwrap().version,
        3,
        "and the next document's above it"
    );
    // Deleted and made again, a part is above every version issued.
    ad.kept_commit(&ctx(), "s", vec![del("p", KeptPin::At(2))])
        .unwrap();
    let w = ad
        .kept_commit(&ctx(), "s", vec![set("p", KeptPin::Absent, "2")])
        .unwrap();
    assert_eq!(w[0].version, Some(4));
    assert_eq!(ad.doc_seq().unwrap(), 4);
}

#[test]
fn a_commit_made_again_under_its_operation_id_lands_once() {
    let (_d, ad, _c) = fresh();
    let op = |digest: &str| {
        ctx().with_op(OpId {
            id: "bot:r1:3:1".into(),
            digest: digest.into(),
        })
    };
    let writes = || vec![set("n", KeptPin::Absent, "1")];
    let first = ad.kept_commit(&op("d1"), "s", writes()).unwrap();
    // The retry's pin no longer holds, yet it answers as the first did.
    let again = ad.kept_commit(&op("d1"), "s", writes()).unwrap();
    assert_eq!(again, first);
    assert_eq!(ad.doc_seq().unwrap(), 1, "the sequence moved once");
    assert_eq!(parts(&ad, "s"), vec![("n".into(), 1, "1".into())]);
    match ad.kept_commit(&op("d2"), "s", writes()) {
        Err(CoreError::Invalid {
            code: "key_reused", ..
        }) => {}
        other => panic!("{other:?}"),
    }
    // A commit that fails records nothing, so its retry runs.
    let other = |pin| {
        ad.kept_commit(
            &ctx().with_op(OpId {
                id: "bot:r1:4:1".into(),
                digest: "x".into(),
            }),
            "s",
            vec![set("n", pin, "2")],
        )
    };
    assert!(other(KeptPin::At(9)).is_err());
    assert_eq!(other(KeptPin::At(1)).unwrap()[0].version, Some(2));
    // Without an operation ID a commit just writes.
    ad.kept_commit(&ctx(), "s", vec![set("n", KeptPin::At(2), "3")])
        .unwrap();
    assert_eq!(parts(&ad, "s")[0].1, 3);
}

/// Fills the store with `n` documents, outside the write path.
fn fill_docs(ad: &AppData, n: i64) {
    let tx = ad.conn.unchecked_transaction().unwrap();
    for i in 0..n {
        tx.execute(
            "INSERT INTO docs (path, collection, json, version, updated_at) VALUES (?1, 'f', '{}', 1, 'x')",
            params![format!("f/{i}")],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn parts_and_documents_share_the_document_quota() {
    let (_d, ad, _c) = fresh();
    let rules = Rules::default();
    fill_docs(&ad, MAX_DOCS - 1);
    // A part takes the last place: a new document is then over the quota.
    ad.kept_commit(&ctx(), "s", vec![set("p", KeptPin::Absent, "1")])
        .unwrap();
    match ad.doc_set(&ctx(), &rules, "t/new", json!({}), lww(), &owner()) {
        Err(CoreError::Invalid {
            code: "quota_exceeded",
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    // An existing part and document stay writable.
    ad.kept_commit(&ctx(), "s", vec![set("p", KeptPin::At(1), "2")])
        .unwrap();
    ad.doc_set(&ctx(), &rules, "f/0", json!({"n": 1}), lww(), &owner())
        .unwrap();
    // The part deleted, the document fits; then a new part does not.
    ad.kept_commit(&ctx(), "s", vec![del("p", KeptPin::At(2))])
        .unwrap();
    ad.doc_set(&ctx(), &rules, "t/new", json!({}), lww(), &owner())
        .unwrap();
    let quota = |r: Result<Vec<KeptWritten>>| match r {
        Err(CoreError::Invalid {
            code: "quota_exceeded",
            message,
        }) => assert!(message.contains("documents and kept parts"), "{message}"),
        other => panic!("{other:?}"),
    };
    quota(ad.kept_commit(&ctx(), "s", vec![set("q", KeptPin::Absent, "1")]));
    assert!(parts(&ad, "s").is_empty());
    // A commit that deletes a part and creates one fits, in either order.
    ad.doc_delete(&ctx(), &rules, "t/new", lww(), &owner())
        .unwrap();
    let q = ad
        .kept_commit(&ctx(), "s", vec![set("q", KeptPin::Absent, "1")])
        .unwrap()[0]
        .version
        .unwrap();
    let w = ad
        .kept_commit(
            &ctx(),
            "s",
            vec![set("r", KeptPin::Absent, "1"), del("q", KeptPin::At(q))],
        )
        .unwrap();
    assert_eq!(w[0].version, Some(q + 1));
    let w = ad
        .kept_commit(
            &ctx(),
            "s",
            vec![del("r", KeptPin::At(q + 1)), set("q", KeptPin::Absent, "1")],
        )
        .unwrap();
    assert_eq!(w[1].version, Some(q + 2));
    // Two made for one removed is over, whatever the order.
    for writes in [
        vec![
            set("a", KeptPin::Absent, "1"),
            set("b", KeptPin::Absent, "1"),
            del("q", KeptPin::At(q + 2)),
        ],
        vec![
            del("q", KeptPin::At(q + 2)),
            set("a", KeptPin::Absent, "1"),
            set("b", KeptPin::Absent, "1"),
        ],
    ] {
        quota(ad.kept_commit(&ctx(), "s", writes));
    }
    assert_eq!(parts(&ad, "s"), vec![("q".into(), q + 2, "1".into())]);
    // A document's quota error says the same.
    match ad.doc_set(&ctx(), &rules, "t/new", json!({}), lww(), &owner()) {
        Err(CoreError::Invalid { message, .. }) => {
            assert!(message.contains("documents and kept parts"), "{message}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_commit_never_leaves_a_state_larger_than_a_whole_read() {
    let (_d, ad, _c) = fresh();
    let budget = 10;
    let commit = |writes: Vec<KeptWrite>| ad.kept_commit_within(&ctx(), "s", writes, budget);
    // 4 + 6 bytes: at the bound.
    commit(vec![
        set("a", KeptPin::Absent, "1234"),
        set("b", KeptPin::Absent, "123456"),
    ])
    .unwrap();
    let over = |r: Result<Vec<KeptWritten>>| {
        assert!(
            matches!(
                r,
                Err(CoreError::Invalid {
                    code: "resource_exhausted",
                    ..
                })
            ),
            "{r:?}"
        )
    };
    // One byte more, as a new part or a grown one: nothing lands.
    over(commit(vec![set("c", KeptPin::Absent, "1")]));
    over(commit(vec![
        set("a", KeptPin::At(1), "12345"),
        set("c", KeptPin::Absent, "1"),
    ]));
    assert_eq!(ad.kept_states().unwrap()[0].bytes, 10);
    // Room made in the same commit counts: a shrunk and a deleted part.
    commit(vec![
        set("a", KeptPin::At(1), "1"),
        set("c", KeptPin::Absent, "123"),
    ])
    .unwrap();
    commit(vec![
        del("b", KeptPin::At(2)),
        set("d", KeptPin::Absent, "123456"),
    ])
    .unwrap();
    assert_eq!(ad.kept_states().unwrap()[0].bytes, 10);
    // Another state has its own bound.
    ad.kept_commit_within(
        &ctx(),
        "t",
        vec![set("a", KeptPin::Absent, "1234567890")],
        budget,
    )
    .unwrap();
}

#[test]
fn debug_output_never_shows_a_value() {
    let secret = r#"{"token":"hunter2"}"#;
    let op = AppDataOp::KeptCommit {
        ctx: ctx(),
        name: "s".into(),
        writes: vec![set("p", KeptPin::Absent, secret)],
    };
    let shown = format!("{op:?}");
    assert!(
        !shown.contains("hunter2") && shown.contains("19 bytes"),
        "{shown}"
    );
    let reply = AppDataReply::KeptParts(vec![KeptPart {
        part: "p".into(),
        version: 1,
        json: secret.into(),
    }]);
    let shown = format!("{reply:?}");
    assert!(
        !shown.contains("hunter2") && shown.contains("19 bytes"),
        "{shown}"
    );
    // As the wire's error for a reply of the wrong shape formats it.
    let e = reply.into_kept_written().unwrap_err().to_string();
    assert!(!e.contains("hunter2"), "{e}");
}

#[test]
fn a_write_on_the_wire_names_its_value_or_null() {
    let write = |v: Value| serde_json::from_value::<KeptWrite>(v);
    assert_eq!(
        write(json!({"part": "p", "pin": "absent", "value": "1"})).unwrap(),
        set("p", KeptPin::Absent, "1")
    );
    assert_eq!(
        write(json!({"part": "p", "pin": {"at": 2}, "value": null})).unwrap(),
        del("p", KeptPin::At(2))
    );
    assert!(
        write(json!({"part": "p", "pin": {"at": 2}})).is_err(),
        "no value"
    );
    assert!(
        write(json!({"part": "p", "pin": {"at": 2}, "valeu": "1", "value": null})).is_err(),
        "an unknown field"
    );
}

#[test]
fn a_part_holds_at_most_its_limit_of_json() {
    let (_d, ad, _c) = fresh();
    let text = |n: usize| format!("\"{}\"", "x".repeat(n - 2));
    let at = text(MAX_KEPT_PART_BYTES);
    assert_eq!(at.len(), MAX_KEPT_PART_BYTES);
    ad.kept_commit(&ctx(), "s", vec![set("big", KeptPin::Absent, &at)])
        .unwrap();
    let (op, part, error) = failed(
        ad.kept_commit(
            &ctx(),
            "s",
            vec![
                set("ok", KeptPin::Absent, "1"),
                set("over", KeptPin::Absent, &text(MAX_KEPT_PART_BYTES + 1)),
            ],
        )
        .unwrap_err(),
    );
    assert_eq!((op, part.as_str()), (1, "over"));
    assert!(matches!(
        error,
        CoreError::Invalid {
            code: "invalid_argument",
            ..
        }
    ));
    let (_, _, error) = failed(
        ad.kept_commit(&ctx(), "s", vec![set("bad", KeptPin::Absent, "{nope")])
            .unwrap_err(),
    );
    assert!(matches!(
        error,
        CoreError::Invalid {
            code: "invalid_argument",
            ..
        }
    ));
    assert_eq!(parts(&ad, "s").len(), 1, "only the first commit landed");
}

#[test]
fn names_follow_the_stores_path_grammar() {
    let (_d, ad, _c) = fresh();
    let refused = |r: Result<Vec<KeptWritten>>| match r {
        Err(CoreError::Invalid {
            code: "invalid_argument",
            ..
        }) => true,
        Err(CoreError::InBatch { error, .. }) => {
            matches!(
                *error,
                CoreError::Invalid {
                    code: "invalid_argument",
                    ..
                }
            )
        }
        _ => false,
    };
    let commit = |name: &str, part: &str| {
        ad.kept_commit(&ctx(), name, vec![set(part, KeptPin::Absent, "1")])
    };
    for name in ["a", "a/b", "a/b/c", "x.y~z:1@2+3_-"] {
        commit(name, "p").unwrap();
    }
    let deep = vec!["a"; MAX_SEGMENTS].join("/");
    commit(&deep, "p").unwrap();
    let long = vec!["a".repeat(200); 6].join("/");
    assert!(long.len() > MAX_PATH_BYTES);
    for name in [
        "",
        "/a",
        "a/",
        "a//b",
        ".",
        "a/../b",
        "a b",
        "é",
        &vec!["a"; MAX_SEGMENTS + 1].join("/"),
        &long,
        &"a".repeat(201),
    ] {
        assert!(refused(commit(name, "p")), "state name {name:?}");
        assert!(ad.kept_read(name, None).is_err(), "read of {name:?}");
        assert!(
            ad.kept_delete(name, &daemon()).is_err(),
            "delete of {name:?}"
        );
    }
    for part in ["", "a/b", "..", "update", "then", "a b"] {
        assert!(refused(commit("s", part)), "part name {part:?}");
        assert!(
            ad.kept_read("s", Some(&[part.to_string()])).is_err(),
            "read of part {part:?}"
        );
    }
    // `Update` and `then.` are other names.
    commit("s", "Update").unwrap();
    commit("s", "then.").unwrap();
    // Names a script's object would inherit are parts like any other.
    for part in ["__proto__", "constructor", "toString"] {
        commit("s", part).unwrap();
    }
    // Each part once; 1 to MAX_BATCH writes; no version pin of 0.
    let (op, _, _) = failed(
        ad.kept_commit(
            &ctx(),
            "t",
            vec![set("a", KeptPin::Absent, "1"), del("a", KeptPin::Absent)],
        )
        .unwrap_err(),
    );
    assert_eq!(op, 1);
    assert!(refused(ad.kept_commit(&ctx(), "t", vec![])));
    let many = (0..=MAX_BATCH)
        .map(|i| set(&format!("p{i}"), KeptPin::Absent, "1"))
        .collect();
    assert!(refused(ad.kept_commit(&ctx(), "t", many)));
    assert!(refused(ad.kept_commit(
        &ctx(),
        "t",
        vec![set("a", KeptPin::At(0), "1")]
    )));
    assert!(ad.kept_read("t", None).unwrap().is_empty());
}

#[test]
fn reads_are_in_part_order_and_states_summarise() {
    let (_d, ad, clock) = fresh();
    ad.kept_commit(
        &ctx(),
        "b",
        vec![
            set("zeta", KeptPin::Absent, "1"),
            set("Alpha", KeptPin::Absent, "22"),
            set("alpha", KeptPin::Absent, "333"),
        ],
    )
    .unwrap();
    clock.advance(60);
    ad.kept_commit(&ctx(), "a/x", vec![set("one", KeptPin::Absent, "[]")])
        .unwrap();
    let names: Vec<String> = ad
        .kept_read("b", None)
        .unwrap()
        .into_iter()
        .map(|p| p.part)
        .collect();
    assert_eq!(names, ["Alpha", "alpha", "zeta"]);
    let some = ad
        .kept_read(
            "b",
            Some(&["zeta".into(), "missing".into(), "Alpha".into()]),
        )
        .unwrap();
    assert_eq!(
        some,
        vec![
            KeptPart {
                part: "Alpha".into(),
                version: 2,
                json: "22".into()
            },
            KeptPart {
                part: "zeta".into(),
                version: 1,
                json: "1".into()
            },
        ]
    );
    assert!(ad.kept_read("none", None).unwrap().is_empty());
    assert!(ad.kept_read("b", Some(&[])).unwrap().is_empty());
    clock.advance(60);
    ad.kept_commit(&ctx(), "b", vec![set("zeta", KeptPin::At(1), "4444")])
        .unwrap();
    assert_eq!(
        ad.kept_states().unwrap(),
        vec![
            KeptState {
                name: "a/x".into(),
                parts: 1,
                bytes: 2,
                updated_at: "2026-11-01T10:01:00.000Z".into(),
            },
            KeptState {
                name: "b".into(),
                parts: 3,
                bytes: 4 + 2 + 3,
                updated_at: "2026-11-01T10:02:00.000Z".into(),
            },
        ]
    );
    // Removing a state removes its parts only.
    assert_eq!(ad.kept_delete("b", &daemon()).unwrap(), 3);
    assert_eq!(ad.kept_delete("b", &daemon()).unwrap(), 0);
    assert_eq!(ad.kept_states().unwrap().len(), 1);
    assert_eq!(parts(&ad, "a/x").len(), 1);
}

#[test]
fn kept_operations_cross_the_wire() {
    let (_d, ad, _c) = fresh();
    let send = |op: AppDataOp| -> AppDataReply {
        let op: AppDataOp = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
        let reply = ad.apply(op);
        serde_json::from_str(&serde_json::to_string(&reply).unwrap()).unwrap()
    };
    let commit = |writes: Vec<KeptWrite>| AppDataOp::KeptCommit {
        ctx: ctx(),
        name: "runs/r".into(),
        writes,
    };
    let w = send(commit(vec![set("a", KeptPin::Absent, r#"{"value":[1]}"#)]))
        .into_kept_written()
        .unwrap();
    assert_eq!(
        w,
        vec![KeptWritten {
            part: "a".into(),
            version: Some(1)
        }]
    );
    match send(commit(vec![set("a", KeptPin::At(7), "1")])).into_kept_written() {
        Err(CoreError::InBatch { op: 0, path, error }) => {
            assert_eq!(path, "a");
            assert!(matches!(
                *error,
                CoreError::DocConflict {
                    current: Some(1),
                    ..
                }
            ));
        }
        other => panic!("{other:?}"),
    }
    match send(commit(vec![set("then", KeptPin::Absent, "1")])).into_kept_written() {
        Err(CoreError::InBatch { error, .. }) => {
            assert!(matches!(
                *error,
                CoreError::Invalid {
                    code: "invalid_argument",
                    ..
                }
            ))
        }
        other => panic!("{other:?}"),
    }
    let read = send(AppDataOp::KeptRead {
        name: "runs/r".into(),
        parts: None,
    })
    .into_kept_parts()
    .unwrap();
    assert_eq!(
        read,
        vec![KeptPart {
            part: "a".into(),
            version: 1,
            json: r#"{"value":[1]}"#.into()
        }]
    );
    // `parts` may be left out.
    let op: AppDataOp = serde_json::from_value(json!({"kept_read": {"name": "runs/r"}})).unwrap();
    assert_eq!(ad.apply(op).into_kept_parts().unwrap(), read);
    assert_eq!(
        send(AppDataOp::KeptStates)
            .into_kept_states()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        send(AppDataOp::KeptDelete {
            name: "runs/r".into(),
            audit: daemon(),
        })
        .into_kept_deleted()
        .unwrap(),
        1
    );
    match send(AppDataOp::KeptDelete {
        name: "a//b".into(),
        audit: daemon(),
    })
    .into_kept_deleted()
    {
        Err(CoreError::Invalid {
            code: "invalid_argument",
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    // The pin's wire form.
    assert_eq!(
        serde_json::to_value(KeptPin::Absent).unwrap(),
        json!("absent")
    );
    assert_eq!(
        serde_json::to_value(KeptPin::At(3)).unwrap(),
        json!({"at": 3})
    );
}

/// Commits a part to state `s` of artifact `id`'s store.
fn keep(st: &Docs<'_>, id: &ArtifactId) {
    st.data(id)
        .unwrap()
        .kept_commit(
            &ctx(),
            "s",
            vec![set("p", KeptPin::Absent, r#"{"secret":1}"#)],
        )
        .unwrap();
}

#[test]
fn the_documents_operations_never_show_a_part() {
    let (_d, store) = store();
    let st = Docs::of(&store);
    let id = artifact_with_caps(&st, json!({"db": {}}));
    let ad = st.data(&id).unwrap();
    let rules = Rules::from_capabilities(&json!({"db": {}})).unwrap();
    let written = ad
        .doc_set(&ctx(), &rules, "t/1", json!({"n": 1}), lww(), &owner())
        .unwrap();
    let audit = ad.audit_seq().unwrap();
    let collections = ad.doc_collections(&rules, None).unwrap();
    let (copied, _) = ad.copy_out(&rules, &owner(), 100, 1 << 20).unwrap();
    let authors = ad.authors().unwrap();
    keep(&st, &id);
    // Nothing the documents' operations answer names the part.
    assert_eq!(ad.doc_collections(&rules, None).unwrap(), collections);
    assert_eq!(
        ad.doc_collections(&rules, Some(&owner())).unwrap(),
        collections
    );
    assert_eq!(
        ad.copy_out(&rules, &owner(), 100, 1 << 20).unwrap(),
        (copied.clone(), false)
    );
    assert_eq!(ad.authors().unwrap(), authors);
    assert_eq!(
        ad.audit_seq().unwrap(),
        audit,
        "a commit writes no audit record"
    );
    for collection in ["s", "t"] {
        let (docs, _) = ad
            .doc_query(
                &rules,
                &DocQuery {
                    collection: collection.into(),
                    ..Default::default()
                },
                &owner(),
            )
            .unwrap();
        assert_eq!(docs.len(), usize::from(collection == "t"));
    }
    assert_eq!(ad.doc_get(&rules, "s/p", &owner()).unwrap(), None);
    // A document's write, and the change it raises, are as before.
    let again = ad
        .doc_set(&ctx(), &rules, "t/1", json!({"n": 1}), lww(), &owner())
        .unwrap();
    assert_eq!(again.change.as_ref().map(|c| c.path.as_str()), Some("t/1"));
    assert!(written.created && !again.created);
    let rows = ad.audit_since(audit).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "doc.write");
    assert!(!rows.iter().any(|r| r.body.contains("secret")));
    // A batch's writes are documents only.
    ad.doc_batch(
        &ctx(),
        &rules,
        vec![BatchWrite {
            path: "t/2".into(),
            op: BatchOp::Delete,
            if_version: None,
        }],
        true,
        &owner(),
    )
    .unwrap();
    assert_eq!(parts(&ad, "s").len(), 1);
}

#[test]
fn a_drafts_copy_takes_documents_and_leaves_parts() {
    let (_d, store) = store();
    let st = Docs::of(&store);
    let id = artifact_with_caps(&st, json!({"db": {}}));
    let draft = artifact_with_caps(&st, json!({"db": {}}));
    let rules = Rules::from_capabilities(&json!({"db": {}})).unwrap();
    let ad = st.data(&id).unwrap();
    ad.doc_set(&ctx(), &rules, "t/1", json!({}), lww(), &owner())
        .unwrap();
    keep(&st, &id);
    let (docs, truncated) = ad.copy_out(&rules, &owner(), 100, 1 << 20).unwrap();
    assert_eq!((docs.len(), truncated), (1, false));
    let into = st.data(&draft).unwrap();
    assert_eq!(into.seed(&docs).unwrap(), 1);
    assert!(into.kept_states().unwrap().is_empty());
    assert_eq!(parts(&ad, "s").len(), 1, "the source keeps its parts");
}

#[test]
fn forks_and_restores_leave_parts_where_they_are() {
    let (_d, store) = store();
    let st = Docs::of(&store);
    let id = artifact_with_caps(&st, json!({"db": {}}));
    keep(&st, &id);
    let before = parts(&st.data(&id).unwrap(), "s");
    let (fork, _) = st.fork_artifact(DAEMON, &id, None, None, None).unwrap();
    let fork = ArtifactId::parse(&fork.id).unwrap();
    assert!(st.data(&fork).unwrap().kept_states().unwrap().is_empty());
    st.restore_version(DAEMON, &id, 1, 1, None).unwrap();
    assert_eq!(parts(&st.data(&id).unwrap(), "s"), before);
}

#[test]
fn deleting_the_artifact_removes_its_parts_with_its_store() {
    let (_d, store) = store();
    let st = Docs::of(&store);
    let id = artifact_with_caps(&st, json!({}));
    keep(&st, &id);
    let file = st.home().app_data_path(&id);
    st.delete_artifact(DAEMON, &id).unwrap();
    let files = !crate::test_util::on_one_connection();
    assert!(!files || !file.exists(), "its store goes with it");
    assert!(st.data(&id).is_err());
}

#[test]
fn a_store_migrated_from_before_kept_state_takes_parts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    {
        let c = Connection::open(&path).unwrap();
        for m in &migrations::MIGRATIONS[..2] {
            c.execute_batch(m).unwrap();
        }
        c.pragma_update(None, "user_version", 2).unwrap();
        c.execute(
            "INSERT INTO docs (path, collection, json, version, updated_at) VALUES ('t/1', 't', '{}', 5, 'x')",
            [],
        )
        .unwrap();
        c.execute("UPDATE doc_seq SET seq = 5", []).unwrap();
    }
    let ad = AppData::open(&path, Arc::new(ManualClock::at("2026-11-01T10:00:00Z"))).unwrap();
    assert_eq!(parts(&ad, "s"), vec![]);
    let w = ad
        .kept_commit(&ctx(), "s", vec![set("p", KeptPin::Absent, "1")])
        .unwrap();
    assert_eq!(w[0].version, Some(6));
}
