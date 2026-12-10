//! One library call on the native sandbox, settled as section 8.8 of the
//! Pack API reference says: a test for each row of its table, the
//! determinism of section 8.9 and replay.

use crate::common::{board, call, call_on, lib, sandbox, tiny};
use async_trait::async_trait;
use clax_bot_js::{CpuClock, CpuMeter};
use clax_bot_sandbox::{
    CancelToken, ErrorKind, Host, HostError, Limits, Sandbox, Script, ScriptOutcome, seeded_random,
};
use clax_pack_run::{
    AllowAll, Deps, Flat, LibraryCall, LibraryDocs, LibraryEnd, LibraryLimits, MemoryJournal, Nest,
    ScratchDocs, Tree, call_library, call_library_at, service_spec,
};
use clax_store::docs::{BatchOp, BatchWrite};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// The code and message a call settled with, for a failed one.
fn failed(settled: &Result<Value, HostError>) -> (&str, &str) {
    match settled {
        Ok(v) => panic!("settled with {v}"),
        Err(e) => (&e.code, &e.message),
    }
}

/// `t`'s `any` with the body `body`.
fn any(body: &str) -> clax_pack::ValidPack {
    tiny(&lib(body, "return 1;", "return null;"))
}

/// `t`'s `count` with the body `body`.
fn count(body: &str) -> clax_pack::ValidPack {
    tiny(&lib("return x;", body, "return null;"))
}

/// `t`'s `maybe` with the body `body`.
fn maybe(body: &str) -> clax_pack::ValidPack {
    tiny(&lib("return x;", "return 1;", body))
}

// Row 1: a value the result type accepts; `undefined` is null.

#[tokio::test]
async fn a_value_the_result_type_accepts_is_the_answer() {
    let out = call(
        &any("return x;"),
        "any",
        vec![json!({"a": [1, "b"]})],
        json!({}),
    )
    .await;
    assert_eq!(out.settled, Ok(json!({"a": [1, "b"]})));
    assert_eq!(out.end, LibraryEnd::Returned);
    let out = call(&count("return 41 + 1;"), "count", vec![], json!({})).await;
    assert_eq!(out.settled, Ok(json!(42)));
}

#[tokio::test]
async fn no_json_return_is_null() {
    for body in [
        "return undefined;",
        "",
        "return () => 1;",
        "return Symbol(\"s\");",
    ] {
        let out = call(&maybe(body), "maybe", vec![], json!({})).await;
        assert_eq!(out.settled, Ok(Value::Null), "{body:?}");
    }
    // And null is judged by the result type like any value.
    let out = call(&count("return;"), "count", vec![], json!({})).await;
    assert_eq!(failed(&out.settled).0, "invalid_result");
}

// Row 2: a value the result type refuses, or over the result limit.

#[tokio::test]
async fn a_value_the_result_type_refuses_is_invalid_result() {
    let out = call(&count("return \"one\";"), "count", vec![], json!({})).await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "invalid_result");
    assert!(message.contains("t.count"), "{message}");
    assert_eq!(out.end, LibraryEnd::Returned);
}

#[tokio::test]
async fn a_value_over_the_result_limit_is_invalid_result() {
    let pack = any("return \"x\".repeat(100);");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let limits = LibraryLimits(Limits {
        max_result_bytes: 64,
        ..Limits::default()
    });
    let out = call_on(
        &sandbox(),
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &MemoryJournal::new(),
        limits,
    )
    .await;
    assert_eq!(failed(&out.settled).0, "invalid_result");
}

// Row 3: conflict and forbidden pass through whatever is declared.

#[tokio::test]
async fn conflict_and_forbidden_pass_through_undeclared() {
    let out = call(
        &count("throw clax.error(\"conflict\", \"another move landed\");"),
        "count",
        vec![],
        json!({}),
    )
    .await;
    assert_eq!(failed(&out.settled), ("conflict", "another move landed"));
    // A read outside needs, not caught.
    let out = call(
        &count("await clax.db.get(\"notes\", \"n1\"); return 1;"),
        "count",
        vec![],
        json!({}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "forbidden");
    assert!(
        message.contains("`notes` is outside the pack's needs"),
        "{message}"
    );
    // A batch's conflict, rethrown.
    let out = call(
        &count(
            "try { await clax.db.batch([{op: \"set\", collection: \"cards\", id: \"c1\", data: {}}]); } catch (e) { throw e; }",
        ),
        "count",
        vec![],
        json!({"cards": {"c1": {}}}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "conflict");
    assert!(message.starts_with("batch write 0 (cards/c1)"), "{message}");
}

// Row 4: a declared code passes, not retryable.

#[tokio::test]
async fn a_declared_code_passes_through() {
    let out = call(
        &any("throw clax.error(\"mine\", \"not yours\");"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    assert_eq!(out.settled, Err(HostError::new("mine", "not yours")));
    assert_eq!(out.end, LibraryEnd::Threw);
    // The message defaults to the code.
    let out = call(
        &any("throw clax.error(\"mine\");"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    assert_eq!(out.settled, Err(HostError::new("mine", "mine")));
}

#[tokio::test]
async fn a_message_is_cut_to_4_kib() {
    let out = call(
        &any("throw clax.error(\"mine\", \"é\".repeat(3000));"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "mine");
    assert_eq!(message.len(), 4096);
    assert!(message.chars().all(|c| c == 'é'));
}

// Row 5: an undeclared code, a core code or `unavailable` is invalid_result.

#[tokio::test]
async fn an_undeclared_code_is_invalid_result_naming_it() {
    for (body, named) in [
        ("throw clax.error(\"mine\", \"m\");", "mine"),
        ("throw clax.error(\"call_limit\");", "call_limit"),
        ("throw clax.error(\"replay_diverged\");", "replay_diverged"),
        ("throw clax.error(\"unavailable\");", "unavailable"),
        (
            "await clax.db.batch([{op: \"set\", collection: \"cards\", id: \"a\", data: {}}]);\nawait clax.db.batch([{op: \"set\", collection: \"cards\", id: \"b\", data: {}}]);\nreturn 1;",
            "one_write",
        ),
        (
            "await clax.db.batch([{op: \"update\", collection: \"cards\", id: \"a\", data: {}}]);\nreturn 1;",
            "invalid",
        ),
    ] {
        let out = call(&count(body), "count", vec![], json!({})).await;
        let (code, message) = failed(&out.settled);
        assert_eq!(code, "invalid_result", "{body}");
        assert!(message.contains(&format!("`{named}`")), "{body}: {message}");
    }
}

// Row 6: anything else is provider_error, naming the cause and the line.

#[tokio::test]
async fn calling_clax_db_set_is_provider_error() {
    let out = call(
        &count("await clax.db.set(\"cards\", \"c1\", {});\nreturn 1;"),
        "count",
        vec![],
        json!({}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "provider_error");
    assert!(message.contains("TypeError"), "{message}");
    assert!(message.contains("t/lib.js"), "{message}");
    assert_eq!(out.end, LibraryEnd::Threw);
}

#[tokio::test]
async fn a_look_alike_of_a_host_error_is_provider_error() {
    for body in [
        "throw {name: \"HostError\", code: \"mine\", message: \"m\", retryable: false};",
        "const e = new Error(\"m\"); e.name = \"HostError\"; e.code = \"mine\"; throw e;",
    ] {
        let out = call(&any(body), "any", vec![Value::Null], json!({})).await;
        assert_eq!(failed(&out.settled).0, "provider_error", "{body}");
    }
}

#[tokio::test]
async fn a_return_json_cannot_write_is_provider_error() {
    for body in ["return 10n;", "const o = {}; o.o = o; return o;"] {
        let out = call(&any(body), "any", vec![Value::Null], json!({})).await;
        assert_eq!(failed(&out.settled).0, "provider_error", "{body}");
    }
}

#[tokio::test]
async fn a_library_the_engine_does_not_compile_is_provider_error() {
    // An early error of strict code the module parser leaves to the
    // engine (section 8.3).
    let out = call(
        &any("eval = 1;\nreturn 1;"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "provider_error");
    assert!(message.contains("SyntaxError"), "{message}");
}

#[tokio::test]
async fn the_error_s_line_is_lib_js_s() {
    // `any`'s body starts at line 2 of lib.js.
    let out = call(
        &any("const a = 1;\nnull.x;\nreturn a;"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let (code, message) = failed(&out.settled);
    assert_eq!(code, "provider_error");
    assert!(message.ends_with("(line 3)"), "{message}");
}

/// A CPU clock whose every reading is a millisecond later than the one
/// before.
struct Tick;
struct TickMeter(std::cell::Cell<u32>);

impl CpuClock for Tick {
    fn start(&self) -> Box<dyn CpuMeter> {
        Box::new(TickMeter(std::cell::Cell::new(0)))
    }
}

impl CpuMeter for TickMeter {
    fn elapsed(&self) -> Duration {
        self.0.set(self.0.get() + 1);
        Duration::from_millis(u64::from(self.0.get()))
    }
}

#[tokio::test]
async fn running_out_of_cpu_is_provider_error_out_of_compute() {
    let pack = any("while (true) {}");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let limits = LibraryLimits(Limits {
        cpu_ms: 1,
        ..Limits::default()
    });
    let out = call_on(
        &sandbox().with_clock(Arc::new(Tick)),
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &MemoryJournal::new(),
        limits,
    )
    .await;
    assert_eq!(failed(&out.settled).0, "provider_error");
    assert_eq!(out.end, LibraryEnd::OutOfCompute(ErrorKind::CpuLimit));
}

#[tokio::test]
async fn running_out_of_calls_is_provider_error() {
    let pack =
        count("for (let i = 0; i < 3; i++) await clax.db.get(\"cards\", \"c1\");\nreturn 1;");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let limits = LibraryLimits(Limits {
        max_calls: 2,
        ..Limits::default()
    });
    let out = call_on(
        &sandbox(),
        &pack,
        "count",
        vec![],
        &docs,
        &MemoryJournal::new(),
        limits,
    )
    .await;
    assert_eq!(failed(&out.settled).0, "provider_error");
    assert_eq!(out.end, LibraryEnd::OutOfCompute(ErrorKind::CallLimit));
}

// Row 7: a sandbox that could take no script.

/// A sandbox that can take no script.
struct Full;

#[async_trait]
impl Sandbox for Full {
    async fn run(&self, _: &Script, _: &dyn Host, _: &Limits, _: &CancelToken) -> ScriptOutcome {
        ScriptOutcome::failed(ErrorKind::Unavailable, "too many scripts at once")
    }
}

#[tokio::test]
async fn a_sandbox_that_takes_no_script_is_unavailable() {
    let pack = count("return 1;");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let out = call_on(
        &Full,
        &pack,
        "count",
        vec![],
        &docs,
        &MemoryJournal::new(),
        LibraryLimits::default(),
    )
    .await;
    let e = out.settled.unwrap_err();
    assert_eq!(e.code, "unavailable");
    assert!(e.retryable);
    assert_eq!(out.end, LibraryEnd::Unavailable);
}

// Row 8: replay.

#[tokio::test]
async fn a_call_run_again_over_its_journal_settles_the_same() {
    let pack = board();
    let docs = ScratchDocs::new(
        &serde_json::from_value(json!({
            "cards": {"c1": {"title": "Spec", "column": "Backlog"}},
            "columns": {"Doing": {"position": 1, "wip_limit": 2}}
        }))
        .unwrap(),
    )
    .unwrap();
    let journal = MemoryJournal::new();
    let args = vec![json!("c1"), json!("Doing")];
    let sandbox = sandbox();
    let run = || {
        call_on(
            &sandbox,
            &pack,
            "move",
            args.clone(),
            &docs,
            &journal,
            LibraryLimits::default(),
        )
    };
    let first = run().await;
    assert_eq!(
        first.settled,
        Ok(json!({"id": "c1", "title": "Spec", "column": "Doing"}))
    );
    // Another writer changes the card the first run moved.
    let c1 = docs.get("cards", "c1").await.unwrap().unwrap();
    docs.write(vec![BatchWrite {
        path: "cards/c1".into(),
        op: BatchOp::Update(json!({"title": "Renamed"})),
        if_version: Some(c1.version),
    }])
    .unwrap();
    let seq = docs.doc_seq().unwrap();
    let again = run().await;
    assert_eq!(again.settled, first.settled);
    assert_eq!(docs.doc_seq().unwrap(), seq, "the second run wrote nothing");
}

#[tokio::test]
async fn a_different_call_at_a_place_is_replay_diverged_whatever_the_library_does() {
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let journal = MemoryJournal::new();
    let first = count("await clax.db.get(\"cards\", \"c1\");\nreturn 1;");
    let out = call_on(
        &sandbox(),
        &first,
        "count",
        vec![],
        &docs,
        &journal,
        LibraryLimits::default(),
    )
    .await;
    assert_eq!(out.settled, Ok(json!(1)));
    let other = count("try { await clax.db.get(\"cards\", \"c2\"); } catch (e) {}\nreturn 2;");
    let out = call_on(
        &sandbox(),
        &other,
        "count",
        vec![],
        &docs,
        &journal,
        LibraryLimits::default(),
    )
    .await;
    assert_eq!(failed(&out.settled).0, "replay_diverged");
    assert_eq!(out.end, LibraryEnd::Diverged);
}

// Section 8.9: the clock and the seed.

#[tokio::test]
async fn the_clock_is_frozen_and_math_random_seeded() {
    let out = call(
        &any("return [Date.now(), new Date().getTime(), Math.random(), Math.random()];"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    let r = seeded_random(0, 2);
    assert_eq!(out.settled, Ok(json!([0, 0, r[0], r[1]])));
}

// Calls that are not run.

#[tokio::test]
async fn a_call_that_cannot_run_is_refused() {
    let pack = board();
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    // `selection` is the page's.
    let out = call_on(
        &sandbox(),
        &pack,
        "selection",
        vec![],
        &docs,
        &MemoryJournal::new(),
        LibraryLimits::default(),
    )
    .await;
    assert_eq!(failed(&out.settled).0, "provider_error");
    assert_eq!(out.end, LibraryEnd::Refused);
    let limits = LibraryLimits(Limits {
        max_calls: 256,
        ..Limits::default()
    });
    assert!(limits.validate().is_err());
    assert!(
        LibraryLimits(Limits {
            max_calls: 255,
            ..Limits::default()
        })
        .validate()
        .is_ok()
    );
    let call = LibraryCall {
        pack: &pack,
        op: "cards",
        args: vec![],
        now_ms: 0,
        seed: 0,
        limits,
    };
    let out = call_library(
        &sandbox(),
        &call,
        &docs,
        &MemoryJournal::new(),
        &AllowAll,
        &CancelToken::new(),
    )
    .await;
    assert_eq!(out.end, LibraryEnd::Refused);
    assert!(failed(&out.settled).1.contains("max_calls"));
}

#[tokio::test]
async fn logs_and_usage_come_back() {
    let out = call(
        &any("console.log(\"read\", 1);\nreturn null;"),
        "any",
        vec![Value::Null],
        json!({}),
    )
    .await;
    assert_eq!(out.logs, vec!["read 1".to_string()]);
    assert_eq!(out.usage.memory_bytes, Limits::default().memory_bytes);
}

/// A call made again (an earlier attempt began it) that runs out before
/// it reaches the write the earlier attempt may have landed ends
/// interrupted, never `provider_error`: its outcome is unknown.
#[tokio::test]
async fn a_call_made_again_that_runs_out_is_interrupted() {
    let pack = any("while (true) {}");
    let docs = ScratchDocs::new(&Default::default()).unwrap();
    let limits = LibraryLimits(Limits {
        cpu_ms: 1,
        ..Limits::default()
    });
    let call = LibraryCall {
        pack: &pack,
        op: "any",
        args: vec![Value::Null],
        now_ms: 0,
        seed: 0,
        limits,
    };
    let journal = MemoryJournal::new();
    let level = Flat {
        journal: &journal,
        docs: &docs,
        gate: &AllowAll,
    };
    let sandbox = sandbox().with_clock(Arc::new(Tick));
    let cancel = CancelToken::new();
    let packs = [];
    let tree = Tree::new(limits);
    tree.began();
    let service = sandbox.serve(service_spec(std::slice::from_ref(&pack), limits));
    let deps = Deps {
        packs: &packs,
        service: &*service,
        cancel: &cancel,
    };
    let out = call_library_at(&call, Nest::new(deps, &level, 0, 0, &tree)).await;
    assert_eq!(out.end, LibraryEnd::Interrupted, "{out:?}");
    assert_eq!(failed(&out.settled).0, "unknown_outcome");
}
