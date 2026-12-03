//! The library host, call by call (sections 3.2 to 3.4, 8.5, 8.6 and
//! 8.9): no engine, `Host::call` driven directly.

use super::{board_needing, seed};
use crate::{
    AllowAll, CODE_ONE_WRITE, CODE_REPLAY_DIVERGED, Gate, LibraryDocs, LibraryHost, MemoryJournal,
    ScratchDocs,
};
use clax_bot_sandbox::{Host, HostError};
use clax_pack::ValidPack;
use clax_store::docs::{BatchOp, BatchWrite};
use serde_json::{Value, json};

// Section 8.5's db.query: every match, under the store's bound.

#[tokio::test]
async fn a_query_past_the_store_s_bound_is_too_large() {
    let big = "x".repeat(250_000);
    let mut cards = serde_json::Map::new();
    for i in 0..135 {
        cards.insert(format!("c{i:03}"), json!({"k": 1, "s": big}));
    }
    let docs = ScratchDocs::new(&seed(json!({ "cards": cards }))).unwrap();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host
        .call("db.query", json!(["cards", {"k": 1}]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "too_large");
    assert!(got.message.contains("33554432"), "{}", got.message);
    // Fewer matches are answered whole.
    let got = host.call("db.query", json!(["cards", {"k": 2}])).await;
    assert_eq!(got, Ok(json!([])));
}

/// A gate that refuses: writes only, or every call; with a retryable
/// error, a gate that could not decide.
struct Deny {
    reads_too: bool,
    retryable: bool,
}

#[async_trait::async_trait]
impl Gate for Deny {
    async fn check(&self, write: bool) -> Result<(), HostError> {
        if !write && !self.reads_too {
            return Ok(());
        }
        let e = HostError::new("forbidden", "the gate says no");
        Err(if self.retryable { e.retryable() } else { e })
    }
}

const DENY_WRITES: Deny = Deny {
    reads_too: false,
    retryable: false,
};

fn board() -> ValidPack {
    board_needing(&["cards", "columns"], &["cards", "columns"])
}

/// Cards c1 (in Backlog) and c2 (in Doing), each at version 1.
fn two_cards() -> ScratchDocs {
    ScratchDocs::new(&seed(json!({
        "cards": {
            "c1": {"title": "Spec", "column": "Backlog"},
            "c2": {"title": "Review", "column": "Doing"}
        }
    })))
    .unwrap()
}

/// Updates `path` to `data` pinned to `version`, as another writer.
async fn change(docs: &ScratchDocs, path: &str, data: Value, version: u64) -> u64 {
    let w = docs
        .write(vec![BatchWrite {
            path: path.into(),
            op: BatchOp::Update(data),
            if_version: Some(version),
        }])
        .unwrap();
    w[0].doc.as_ref().unwrap().version
}

fn code(r: &Result<Value, HostError>) -> &str {
    match r {
        Ok(v) => panic!("answered {v}"),
        Err(e) => &e.code,
    }
}

fn update(collection: &str, id: &str, pin: Option<u64>) -> Value {
    let mut w = json!({"op": "update", "collection": collection, "id": id, "data": {"x": 1}});
    if let Some(p) = pin {
        w["if_version"] = json!(p);
    }
    w
}

#[tokio::test]
async fn the_3_3_table_as_calls() {
    let rows = [
        ("cards", "cards", true),
        ("cards", "cards/c1/notes", false),
        ("cards", "card", false),
        ("cards/*/notes", "cards/c1/notes", true),
        ("cards/*/notes", "cards/c1/notes/n1/replies", false),
        ("cards/*/notes", "cards/notes", false),
        ("boards/*/columns", "boards/b1/columns", true),
        ("boards/*/columns", "boards/b1/cards", false),
        ("*", "cards", true),
        ("*", "boards/b1/columns", false),
        ("*/*/notes", "cards/c1/notes", true),
        ("*/*/*", "data/users/v_0123456789abcdef012345", false),
        ("Cards", "cards", false),
    ];
    let docs = ScratchDocs::new(&seed(json!({}))).unwrap();
    for (pattern, collection, covered) in rows {
        let pack = board_needing(&[pattern], &[]);
        let journal = MemoryJournal::new();
        let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
        let got = host.call("db.list", json!([collection])).await;
        if covered {
            assert_eq!(
                got,
                Ok(json!({"docs": [], "next_cursor": null})),
                "{pattern} covers {collection}"
            );
        } else {
            assert_eq!(
                code(&got),
                "forbidden",
                "{pattern} does not cover {collection}"
            );
            let message = &got.unwrap_err().message;
            let why = if collection.starts_with("data/users") {
                "is private to each viewer"
            } else {
                "outside the pack's needs"
            };
            assert!(message.contains(why), "{message}");
            assert!(message.contains(collection), "{message}");
        }
    }
}

#[tokio::test]
async fn data_users_is_never_covered() {
    let docs = ScratchDocs::new(&seed(json!({
        "data/users/u1/notes": {"n1": {"t": 1}}
    })))
    .unwrap();
    for pattern in ["*/*/*", "data/*/*", "data/*/*/*/*"] {
        let pack = board_needing(&[pattern], &[pattern]);
        let journal = MemoryJournal::new();
        let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
        for (op, args) in [
            ("db.list", json!(["data/users/u1"])),
            ("db.list", json!(["data/users/u1/notes"])),
            ("db.get", json!(["data/users/u1/notes", "n1"])),
            ("db.query", json!(["data/users/u1/notes", {}])),
        ] {
            let got = host.call(op, args.clone()).await;
            assert_eq!(code(&got), "forbidden", "{pattern}: {op} {args}");
        }
        let collections = host.call("db.collections", json!([])).await.unwrap();
        assert_eq!(collections, json!([]), "{pattern}");
    }
}

#[tokio::test]
async fn an_id_holding_a_slash_is_checked_at_its_document_s_collection() {
    let docs = ScratchDocs::new(&seed(json!({"cards/c1/notes": {"n1": {"t": 1}}}))).unwrap();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host.call("db.get", json!(["cards", "c1/notes/n1"])).await;
    assert_eq!(code(&got), "forbidden");
    let got = host
        .call(
            "db.batch",
            json!([[{"op": "set", "collection": "cards", "id": "c1/notes/n2", "data": {}}]]),
        )
        .await;
    assert_eq!(code(&got), "forbidden");
}

// Section 6.4: a library's write of a variant is checked as every
// writer's is.

#[tokio::test]
async fn a_library_s_write_of_a_variant_is_checked() {
    let docs = ScratchDocs::new(&seed(json!({}))).unwrap();
    let pack = board_needing(&["clax:agents"], &["clax:agents"]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host
        .call(
            "db.batch",
            json!([[{"op": "set", "collection": "clax:agents", "id": "mine",
                     "data": {"base": "board/groomer", "kind": "task"}}]]),
        )
        .await;
    let Err(e) = got else {
        panic!("answered {got:?}")
    };
    assert_eq!(e.code, "invalid", "{e:?}");
    assert!(e.message.contains("unknown_field: /kind: "), "{e:?}");
    assert_eq!(docs.doc_seq().unwrap(), 0, "nothing written");
}

#[tokio::test]
async fn collections_are_filtered_by_read_and_write_and_never_refused() {
    let docs = ScratchDocs::new(&seed(json!({
        "cards": {"c1": {}},
        "columns": {"Doing": {}},
        "notes": {"n1": {}},
        "data/users/u1/notes": {"n1": {}}
    })))
    .unwrap();
    let pack = board_needing(&["cards"], &["columns"]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        host.call("db.collections", json!([])).await,
        Ok(json!(["cards", "columns"]))
    );
    let none = board_needing(&[], &[]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&none, &docs, &journal, &AllowAll);
    assert_eq!(host.call("db.collections", json!([])).await, Ok(json!([])));
}

#[tokio::test]
async fn reads_answer_as_clax_s_own_db() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let c1 = json!({"id": "c1", "version": 1, "data": {"title": "Spec", "column": "Backlog"}});
    let c2 = json!({"id": "c2", "version": 1, "data": {"title": "Review", "column": "Doing"}});
    assert_eq!(
        host.call("db.get", json!(["cards", "c1"])).await,
        Ok(c1.clone())
    );
    assert_eq!(
        host.call("db.get", json!(["cards", "c9"])).await,
        Ok(Value::Null)
    );
    assert_eq!(
        host.call("db.list", json!(["cards", {"limit": 1}])).await,
        Ok(json!({"docs": [c1.clone()], "next_cursor": "c1"}))
    );
    assert_eq!(
        host.call("db.list", json!(["cards", {"cursor": "c1"}]))
            .await,
        Ok(json!({"docs": [c2.clone()], "next_cursor": null}))
    );
    assert_eq!(
        host.call("db.query", json!(["cards", {"column": "Doing"}]))
            .await,
        Ok(json!([c2]))
    );
}

// Section 8.5's checks, each before the next.

#[tokio::test]
async fn check_1_the_arguments_come_before_everything() {
    let docs = two_cards();
    let pack = board_needing(&[], &[]);
    let journal = MemoryJournal::new();
    let deny = Deny {
        reads_too: true,
        retryable: false,
    };
    let host = LibraryHost::new(&pack, &docs, &journal, &deny);
    // Outside needs and refused by the gate, but its arguments are wrong.
    assert_eq!(
        code(&host.call("db.get", json!([1, 2])).await),
        "invalid_args"
    );
    assert_eq!(
        code(&host.call("db.batch", json!([[{"op": "move"}]])).await),
        "invalid_args"
    );
    // That batch was the call's one write, refused as it was.
    assert_eq!(
        code(
            &host
                .call("db.batch", json!([[update("cards", "c1", Some(1))]]))
                .await
        ),
        CODE_ONE_WRITE
    );
}

#[tokio::test]
async fn check_2_one_write_comes_before_needs() {
    let docs = two_cards();
    let pack = board_needing(&["cards"], &["cards"]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    host.call("db.batch", json!([[update("cards", "c1", Some(1))]]))
        .await
        .unwrap();
    // A second batch, on a collection outside needs.
    let got = host
        .call("db.batch", json!([[update("columns", "Doing", Some(1))]]))
        .await;
    assert_eq!(code(&got), CODE_ONE_WRITE);
}

#[tokio::test]
async fn a_second_batch_after_a_failed_one_is_one_write() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    // Refused for its pin.
    let got = host
        .call("db.batch", json!([[update("cards", "c1", None)]]))
        .await;
    assert_eq!(code(&got), "invalid");
    let got = host
        .call("db.batch", json!([[update("cards", "c1", Some(1))]]))
        .await;
    assert_eq!(code(&got), CODE_ONE_WRITE);
    assert!(host.wrote());
    assert_eq!(docs.doc_seq().unwrap(), 1, "nothing was written");
}

#[tokio::test]
async fn check_3_needs_comes_before_the_gate() {
    let docs = two_cards();
    let pack = board_needing(&["cards"], &["cards"]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &DENY_WRITES);
    let got = host
        .call("db.batch", json!([[update("columns", "Doing", None)]]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "forbidden");
    assert!(
        got.message.contains("outside the pack's needs"),
        "{}",
        got.message
    );
    assert!(
        got.message.starts_with("batch write 0 (columns/Doing)"),
        "{}",
        got.message
    );
}

#[tokio::test]
async fn check_4_a_write_s_gate_is_asked_inside_the_write_after_pins() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &DENY_WRITES);
    // Reads pass a gate that refuses writes.
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    // A pin that breaks 8.6 is refused before the write asks the gate.
    let got = host
        .call("db.batch", json!([[update("cards", "c1", Some(7))]]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "invalid");
    // A batch the pins pass reaches the write, whose gate refuses it.
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &DENY_WRITES);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let got = host
        .call("db.batch", json!([[update("cards", "c1", Some(1))]]))
        .await
        .unwrap_err();
    assert_eq!(got, HostError::new("forbidden", "the gate says no"));
    assert_eq!(docs.doc_seq().unwrap(), 1, "nothing was written");
    let rows = journal.rows();
    assert_eq!(
        rows[&2].result,
        json!({"code": "forbidden", "message": "the gate says no"})
    );
}

/// A gate whose hash is withdrawn when the write asks it: it refuses that
/// write and every read after it.
#[derive(Default)]
struct WithdrawnAtTheWrite {
    withdrawn: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Gate for WithdrawnAtTheWrite {
    async fn check(&self, write: bool) -> Result<(), HostError> {
        use std::sync::atomic::Ordering;
        if write {
            self.withdrawn.store(true, Ordering::SeqCst);
        }
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(HostError::new("forbidden", "pack_data_changed: withdrawn"));
        }
        Ok(())
    }
}

/// A batch the gate refuses wrote nothing, so the call's tree has not
/// landed: a read after it is still asked of the gate, and a failure
/// after it is not one whose outcome is unknown.
#[tokio::test]
async fn a_refused_batch_lands_nothing_and_later_reads_are_still_gated() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let gate = WithdrawnAtTheWrite::default();
    let host = LibraryHost::new(&pack, &docs, &journal, &gate);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let got = host
        .call("db.batch", json!([[update("cards", "c1", Some(1))]]))
        .await;
    assert_eq!(code(&got), "forbidden");
    assert_eq!(docs.doc_seq().unwrap(), 1, "nothing was written");
    assert!(!host.landed(), "a refused batch landed the tree");
    let got = host.call("db.get", json!(["cards", "c2"])).await;
    assert_eq!(code(&got), "forbidden");
}

#[tokio::test]
async fn the_gate_refuses_reads_too() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let deny = Deny {
        reads_too: true,
        retryable: false,
    };
    let host = LibraryHost::new(&pack, &docs, &journal, &deny);
    assert_eq!(
        code(&host.call("db.get", json!(["cards", "c1"])).await),
        "forbidden"
    );
    assert_eq!(
        code(&host.call("db.collections", json!([])).await),
        "forbidden"
    );
}

#[tokio::test]
async fn a_gate_that_cannot_decide_breaks_the_host_and_keeps_nothing() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let deny = Deny {
        reads_too: true,
        retryable: true,
    };
    let host = LibraryHost::new(&pack, &docs, &journal, &deny);
    let got = host
        .call("db.get", json!(["cards", "c1"]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "unavailable");
    assert!(got.retryable);
    assert!(host.broken().is_some());
    assert!(journal.rows().is_empty());
    // Every later call rejects as well, and reaches nothing.
    assert_eq!(
        code(&host.call("db.collections", json!([])).await),
        "unavailable"
    );
    assert_eq!(host.calls(), 1);
}

#[tokio::test]
async fn check_5_pins_come_before_the_store() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let now = change(&docs, "cards/c1", json!({"column": "Done"}), 1).await;
    // Pinned to the version the store holds now, not the one read: the
    // store would take it, the pinning rule does not.
    let got = host
        .call("db.batch", json!([[update("cards", "c1", Some(now))]]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "invalid");
    assert_eq!(
        got.message,
        "batch write 0 (cards/c1): this call read it at version 1; pin if_version to 1"
    );
    assert_eq!(journal.rows()[&2].result["op"], json!(0));
    assert_eq!(journal.rows()[&2].result["path"], json!("cards/c1"));
}

#[tokio::test]
async fn check_6_the_store_refuses_with_its_code_and_the_row_names_the_entry() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    host.call("db.get", json!(["cards", "c2"])).await.unwrap();
    let now = change(&docs, "cards/c2", json!({"column": "Done"}), 1).await;
    let got = host
        .call(
            "db.batch",
            json!([[
                update("cards", "c1", Some(1)),
                update("cards", "c2", Some(1))
            ]]),
        )
        .await
        .unwrap_err();
    assert_eq!(got.code, "conflict");
    assert_eq!(
        got.message,
        format!(
            "batch write 1 (cards/c2): document cards/c2 is at version {now}; read it again and redo the write"
        )
    );
    let row = &journal.rows()[&3];
    assert!(!row.ok);
    assert_eq!(
        row.result,
        json!({"code": "conflict", "message": got.message, "op": 1, "path": "cards/c2"})
    );
    // All or nothing: c1 was not written either.
    let c1 = docs.get("cards", "c1").await.unwrap().unwrap();
    assert_eq!(c1.version, 1);
}

// Section 8.6's pins.

#[tokio::test]
async fn an_update_and_a_delete_pinned_to_the_version_read_land() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.list", json!(["cards"])).await.unwrap();
    let got = host
        .call(
            "db.batch",
            json!([[
                update("cards", "c1", Some(1)),
                {"op": "delete", "collection": "cards", "id": "c2", "if_version": 1}
            ]]),
        )
        .await
        .unwrap();
    assert_eq!(
        got,
        json!([{"id": "c1", "version": 2}, {"id": "c2", "version": 1}])
    );
    assert!(docs.get("cards", "c2").await.unwrap().is_none());
}

#[tokio::test]
async fn a_set_of_a_document_read_pins_its_version() {
    let docs = two_cards();
    let pack = board();
    let set = |pin: Option<u64>| {
        let mut w =
            json!({"op": "set", "collection": "cards", "id": "c1", "data": {"title": "New"}});
        if let Some(p) = pin {
            w["if_version"] = json!(p);
        }
        json!([[w]])
    };
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.query", json!(["cards", {"column": "Backlog"}]))
        .await
        .unwrap();
    let got = host.call("db.batch", set(None)).await.unwrap_err();
    assert_eq!(got.code, "invalid");
    assert!(
        got.message.contains("pin if_version to 1"),
        "{}",
        got.message
    );

    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    assert_eq!(
        host.call("db.batch", set(Some(1))).await,
        Ok(json!([{"id": "c1", "version": 2}]))
    );
}

#[tokio::test]
async fn a_set_of_a_document_not_read_creates_it_or_conflicts() {
    let docs = two_cards();
    let pack = board();
    let set = |id: &str| json!([[{"op": "set", "collection": "cards", "id": id, "data": {}}]]);
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        host.call("db.batch", set("c3")).await,
        Ok(json!([{"id": "c3", "version": 2}]))
    );
    // c1 exists: an unpinned set is a create, and the store refuses it.
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host.call("db.batch", set("c1")).await.unwrap_err();
    assert_eq!(got.code, "conflict");
    assert!(
        got.message
            .starts_with("batch write 0 (cards/c1): document cards/c1 exists"),
        "{}",
        got.message
    );
    // A pin on a document the call did not read is refused for a set.
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host
        .call(
            "db.batch",
            json!([[{"op": "set", "collection": "cards", "id": "c1", "data": {}, "if_version": 1}]]),
        )
        .await;
    assert_eq!(code(&got), "invalid");
}

#[tokio::test]
async fn a_document_read_as_absent_has_no_version_to_pin() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        host.call("db.get", json!(["cards", "c9"])).await,
        Ok(Value::Null)
    );
    let got = host
        .call(
            "db.batch",
            json!([[{"op": "set", "collection": "cards", "id": "c9", "data": {}, "if_version": 1}]]),
        )
        .await;
    assert_eq!(code(&got), "invalid");

    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c9"])).await.unwrap();
    let got = host
        .call("db.batch", json!([[update("cards", "c9", Some(1))]]))
        .await;
    assert_eq!(code(&got), "invalid");

    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c9"])).await.unwrap();
    assert_eq!(
        host.call(
            "db.batch",
            json!([[{"op": "set", "collection": "cards", "id": "c9", "data": {"t": 1}}]])
        )
        .await,
        Ok(json!([{"id": "c9", "version": 2}]))
    );
}

#[tokio::test]
async fn an_update_or_a_delete_not_read_keeps_the_pin_it_carries() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        host.call(
            "db.batch",
            json!([[
                update("cards", "c1", Some(1)),
                {"op": "delete", "collection": "cards", "id": "c2", "if_version": 1}
            ]])
        )
        .await,
        Ok(json!([{"id": "c1", "version": 2}, {"id": "c2", "version": 1}]))
    );
    // Without a pin, an update is refused before the store.
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let got = host
        .call("db.batch", json!([[update("cards", "c1", None)]]))
        .await
        .unwrap_err();
    assert_eq!(got.code, "invalid");
    assert!(
        got.message.starts_with("batch write 0 (cards/c1): "),
        "{}",
        got.message
    );
}

#[tokio::test]
async fn the_pin_of_a_document_read_twice_is_the_last_read_s() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let now = change(&docs, "cards/c1", json!({"column": "Done"}), 1).await;
    let again = host.call("db.list", json!(["cards"])).await.unwrap();
    assert_eq!(again["docs"][0]["version"], json!(now));
    assert_eq!(
        code(
            &host
                .call("db.batch", json!([[update("cards", "c1", Some(1))]]))
                .await
        ),
        "invalid"
    );
    let journal = MemoryJournal::new();
    let host = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    host.call("db.get", json!(["cards", "c1"])).await.unwrap();
    assert_eq!(
        host.call("db.batch", json!([[update("cards", "c1", Some(now))]]))
            .await,
        Ok(json!([{"id": "c1", "version": now + 1}]))
    );
}

// Replay (section 8.9).

#[tokio::test]
async fn a_row_answers_its_call_without_the_store() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let first = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    let c1 = first.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let refused = first.call("db.list", json!(["notes"])).await;
    change(&docs, "cards/c1", json!({"column": "Done"}), 1).await;
    let again = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(again.call("db.get", json!(["cards", "c1"])).await, Ok(c1));
    // A refusal has its row too, and is answered from it.
    assert_eq!(again.call("db.list", json!(["notes"])).await, refused);
    assert!(!journal.rows()[&2].ok);
}

#[tokio::test]
async fn a_different_call_at_a_place_diverges() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let first = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    first.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let again = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        code(&again.call("db.get", json!(["cards", "c2"])).await),
        CODE_REPLAY_DIVERGED
    );
    assert!(again.diverged().is_some());
    // Nothing later reaches the journal or the store.
    assert_eq!(
        code(&again.call("db.collections", json!([])).await),
        CODE_REPLAY_DIVERGED
    );
    assert_eq!(journal.rows().len(), 1);
    let other_op = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    assert_eq!(
        code(&other_op.call("db.list", json!(["cards"])).await),
        CODE_REPLAY_DIVERGED
    );
}

#[tokio::test]
async fn a_batch_made_again_under_its_operation_id_writes_once() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let batch = json!([[update("cards", "c1", Some(1))]]);
    let first = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    first.call("db.get", json!(["cards", "c1"])).await.unwrap();
    let wrote = first.call("db.batch", batch.clone()).await.unwrap();
    let seq = docs.doc_seq().unwrap();
    // A crash between the write and its row.
    journal.forget(2);
    let again = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    again.call("db.get", json!(["cards", "c1"])).await.unwrap();
    assert_eq!(again.call("db.batch", batch).await, Ok(wrote));
    assert_eq!(docs.doc_seq().unwrap(), seq, "nothing was written again");
    assert!(journal.rows()[&2].ok);
}

#[tokio::test]
async fn a_replayed_batch_is_the_call_s_one_write() {
    let docs = two_cards();
    let pack = board();
    let journal = MemoryJournal::new();
    let batch = json!([[update("cards", "c1", Some(1))]]);
    let first = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    first.call("db.batch", batch.clone()).await.unwrap();
    let again = LibraryHost::new(&pack, &docs, &journal, &AllowAll);
    again.call("db.batch", batch).await.unwrap();
    assert_eq!(
        code(
            &again
                .call("db.batch", json!([[update("cards", "c2", Some(1))]]))
                .await
        ),
        CODE_ONE_WRITE
    );
}
