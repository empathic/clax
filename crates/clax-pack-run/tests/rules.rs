//! Rules of sections 8.5, 8.6 and 8.8 of the Pack API reference, through
//! whole library calls on the native sandbox: queries past one page,
//! private paths under the clax's own rules, batches made at once, too
//! large or naming a document twice, the memory limit, cancellation and
//! codes a library mints.

use crate::common::{board, call, call_on, lib, sandbox, tiny, tiny_needing};
use crate::interrupted::Faulty;
use clax_bot_sandbox::{CancelToken, ErrorKind, HostError, Limits, MIN_MEMORY_BYTES};
use clax_core::db::Rules;
use clax_pack_run::{
    AllowAll, LibraryCall, LibraryEnd, LibraryLimits, MemoryJournal, ScratchDocs, call_library,
};
use serde_json::{Map, Value, json};

fn failed(settled: &Result<Value, HostError>) -> (&str, &str) {
    match settled {
        Ok(v) => panic!("settled with {v}"),
        Err(e) => (&e.code, &e.message),
    }
}

/// `t`'s `any` with the body `body`, reading and writing `cards`.
fn any(body: &str) -> clax_pack::ValidPack {
    tiny(&lib(body, "return 1;", "return null;"))
}

/// A store of `n` cards in Doing, `c000` on, and a column Doing whose
/// limit is `limit`, with one card in Backlog to move.
fn crowded(n: usize, limit: usize) -> Value {
    let mut cards = Map::new();
    for i in 0..n {
        cards.insert(format!("c{i:03}"), json!({"title": "t", "column": "Doing"}));
    }
    cards.insert(
        "mv".into(),
        json!({"title": "Move me", "column": "Backlog"}),
    );
    json!({
        "cards": cards,
        "columns": {"Doing": {"position": 1, "wip_limit": limit}, "Backlog": {"position": 0}}
    })
}

#[tokio::test]
async fn query_answers_every_match_past_one_page() {
    let out = call(
        &any("return (await clax.db.query(\"cards\", {column: \"Doing\"})).length;"),
        "any",
        vec![Value::Null],
        crowded(150, 150),
    )
    .await;
    assert_eq!(out.settled, Ok(json!(150)));
    // A list without a limit keeps its page and its cursor.
    let out = call(
        &any("const p = await clax.db.list(\"cards\");\nreturn [p.docs.length, p.next_cursor];"),
        "any",
        vec![Value::Null],
        crowded(150, 150),
    )
    .await;
    assert_eq!(out.settled, Ok(json!([100, "c099"])));
}

#[tokio::test]
async fn the_example_s_work_in_progress_limit_holds_past_100_cards() {
    // Doing holds 150 cards and may hold 150: the move is refused.
    let out = call(
        &board(),
        "move",
        vec![json!("mv"), json!("Doing")],
        crowded(150, 150),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "wip_limit");
    assert_eq!(message, "Doing holds 150 cards; its limit is 150");
    // One card fewer, and the move lands.
    let out = call(
        &board(),
        "move",
        vec![json!("mv"), json!("Doing")],
        crowded(149, 150),
    )
    .await;
    assert_eq!(
        out.settled,
        Ok(json!({"id": "mv", "title": "Move me", "column": "Doing"}))
    );
}

#[tokio::test]
async fn a_negative_pin_is_invalid_args() {
    let out = call(
        &any(
            "try { await clax.db.batch([{op: \"set\", collection: \"cards\", id: \"c9\", data: {}, if_version: -1}]); } catch (e) { return [e.code, e.message]; }",
        ),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let v = out.settled.unwrap();
    assert_eq!(v[0], json!("invalid_args"));
    assert!(v[1].as_str().unwrap().contains("if_version"), "{v}");
}

#[tokio::test]
async fn a_self_prefix_of_the_clax_s_own_rules_is_never_covered() {
    let mut docs = Faulty::new(json!({"votes": {"v1": {"up": true}}}));
    docs.rules = Rules::from_capabilities(&json!({
        "db": {"rules": [{"path": "votes/{self}", "write": "interact"}]}
    }))
    .unwrap();
    let pack = tiny_needing(
        &["votes", "votes/*/ballots"],
        &lib(
            "const r = {};\nfor (const c of [\"votes\", \"votes/v1/ballots\"]) { try { await clax.db.list(c); r[c] = \"read\"; } catch (e) { r[c] = [e.code, e.message]; } }\nr.collections = await clax.db.collections();\nreturn r;",
            "return 1;",
            "return null;",
        ),
    );
    let out = call_on(
        &sandbox(),
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &MemoryJournal::new(),
        LibraryLimits::default(),
    )
    .await;
    let r = out.settled.unwrap();
    for c in ["votes", "votes/v1/ballots"] {
        assert_eq!(r[c][0], json!("forbidden"), "{r}");
        assert!(
            r[c][1]
                .as_str()
                .unwrap()
                .contains("is private to each viewer"),
            "{r}"
        );
    }
    assert_eq!(r["collections"], json!([]));
}

#[tokio::test]
async fn batches_made_at_once_are_still_one_write() {
    let out = call(
        &any(
            "const w = (id) => clax.db.batch([{op: \"set\", collection: \"cards\", id, data: {}}]);\nconst r = await Promise.allSettled([w(\"a\"), w(\"b\")]);\nreturn r.map((x) => x.status === \"fulfilled\" ? x.value : x.reason.code);",
        ),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    assert_eq!(
        out.settled,
        Ok(json!([[{"id": "a", "version": 1}], "one_write"]))
    );
}

#[tokio::test]
async fn a_batch_over_50_or_naming_a_document_twice_is_invalid() {
    let out = call(
        &any(
            "const w = [];\nfor (let i = 0; i < 51; i++) w.push({op: \"set\", collection: \"cards\", id: \"c\" + i, data: {}});\ntry { await clax.db.batch(w); } catch (e) { return [e.code, e.message]; }",
        ),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let v = out.settled.unwrap();
    assert_eq!(v[0], json!("invalid"), "{v}");
    assert!(v[1].as_str().unwrap().contains("50"), "{v}");
    let out = call(
        &any(
            "const s = {op: \"set\", collection: \"cards\", id: \"a\", data: {}};\ntry { await clax.db.batch([s, s]); } catch (e) { return [e.code, e.message]; }",
        ),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let v = out.settled.unwrap();
    assert_eq!(v[0], json!("invalid"), "{v}");
    assert!(
        v[1].as_str()
            .unwrap()
            .starts_with("batch write 1 (cards/a)"),
        "{v}"
    );
}

#[tokio::test]
async fn a_delete_answers_the_version_it_deleted() {
    let out = call(
        &any(
            "const c = await clax.db.get(\"cards\", \"c1\");\nreturn await clax.db.batch([{op: \"delete\", collection: \"cards\", id: \"c1\", if_version: c.version}]);",
        ),
        "any",
        vec![Value::Null],
        json!({"cards": {"c1": {}}}),
    )
    .await;
    assert_eq!(out.settled, Ok(json!([{"id": "c1", "version": 1}])));
}

#[tokio::test]
async fn running_out_of_memory_is_provider_error_out_of_compute() {
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let out = call_on(
        &sandbox(),
        &any("const a = [];\nwhile (true) a.push(\"x\".repeat(100000) + a.length);"),
        "any",
        vec![Value::Null],
        &docs,
        &MemoryJournal::new(),
        LibraryLimits(Limits {
            memory_bytes: MIN_MEMORY_BYTES,
            ..Limits::default()
        }),
    )
    .await;
    assert_eq!(failed(&out.settled).0, "provider_error");
    assert_eq!(out.end, LibraryEnd::OutOfCompute(ErrorKind::MemoryLimit));
}

#[tokio::test]
async fn a_cancelled_call_settles_cancelled() {
    let pack = any("while (true) {}");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let call = LibraryCall {
        pack: &pack,
        op: "any",
        args: vec![Value::Null],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    let out = call_library(
        &sandbox(),
        &call,
        &docs,
        &MemoryJournal::new(),
        &AllowAll,
        &cancel,
    )
    .await;
    assert_eq!(out.end, LibraryEnd::Cancelled);
    let e = out.settled.unwrap_err();
    assert_eq!(e.code, "cancelled");
    assert!(!e.retryable);
}

#[tokio::test]
async fn forbidden_minted_by_the_library_passes_through() {
    let out = call(
        &tiny(&lib(
            "return x;",
            "throw clax.error(\"forbidden\", \"not for this board\");",
            "return null;",
        )),
        "count",
        vec![],
        json!({}),
    )
    .await;
    assert_eq!(failed(&out.settled), ("forbidden", "not for this board"));
}
