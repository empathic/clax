//! One library service across many calls (the Pack API reference, 8.4
//! and 8.9): the calls a caller makes while it holds a service run in
//! it, one service started once; what a library keeps in memory is a
//! cache that a later call in the same service sees and a service
//! started again does not; a call that throws leaves the service as it
//! was, and one that runs out or is cancelled takes it down, the next
//! call starting it again, cold. A step made again replays its journaled
//! calls and makes the others against a cold service: a library that
//! keeps the contract answers as it did, and one that does not answers
//! otherwise, silently or `replay_diverged`, as the tests below show.

use crate::common::{Counting, sandbox, tiny};
use clax_bot_js::{CpuClock, CpuMeter};
use clax_bot_sandbox::{CancelToken, ErrorKind, Limits, Sandbox, Service};
use clax_pack::ValidPack;
use clax_pack_run::{
    AllowAll, Deps, Flat, LibraryCall, LibraryEnd, LibraryLimits, LibraryOutcome, MemoryJournal,
    Nest, ScratchDocs, Tree, call_library_at, service_spec,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// The pack `t` whose `any(x)` keeps a count and a cache in its module:
/// `x` null answers the count after this call; `"get"` reads `cards/c1`
/// the first time and then answers from its cache; `"read"` reads it
/// every time; `"write"` reads it unless cached, then writes it;
/// `"throw"` throws; `"spend"` makes three reads; `"hang"` awaits what
/// never settles; `"spin"` loops forever. `count` answers the count
/// without changing it; `maybe` the cache, or null.
fn kept() -> ValidPack {
    tiny(concat!(
        "let n = 0;\n",
        "let cached = null;\n",
        "export async function any(x) {\n",
        "  n += 1;\n",
        "  if (x === \"get\" || x === \"write\") {\n",
        "    if (cached === null) cached = await clax.db.get(\"cards\", \"c1\");\n",
        "    if (x === \"write\") await clax.db.batch([{ op: \"update\", collection: \"cards\", id: \"c1\", data: { n }, if_version: cached.version }]);\n",
        "    return cached.data;\n",
        "  }\n",
        "  if (x === \"read\") return (await clax.db.get(\"cards\", \"c1\")).data;\n",
        "  if (x === \"throw\") throw new Error(\"no\");\n",
        "  if (x === \"spend\") { for (let i = 0; i < 3; i++) await clax.db.get(\"cards\", \"c1\"); return 3; }\n",
        "  if (x === \"hang\") await new Promise(() => {});\n",
        "  if (x === \"spin\") for (;;) {}\n",
        "  return n;\n",
        "}\n",
        "export async function count() {\n",
        "  return n;\n",
        "}\n",
        "export async function maybe() {\n",
        "  return cached === null ? null : 1;\n",
        "}\n",
    ))
}

/// A CPU clock whose every reading is a millisecond later than the one
/// before: a loop runs out of a small CPU limit whatever the machine's
/// load.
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

fn store() -> ScratchDocs {
    ScratchDocs::new(&serde_json::from_value(json!({"cards": {"c1": {"n": 0}}})).unwrap()).unwrap()
}

/// One call of `op` of `pack` on `args` on `service`, over `docs` and
/// `journal`, under `limits`.
async fn on(
    service: &dyn Service,
    pack: &ValidPack,
    op: &str,
    args: Vec<Value>,
    docs: &ScratchDocs,
    journal: &MemoryJournal,
    limits: LibraryLimits,
    cancel: &CancelToken,
) -> LibraryOutcome {
    let call = LibraryCall {
        pack,
        op,
        args,
        now_ms: 0,
        seed: 0,
        limits,
    };
    let level = Flat {
        journal,
        docs,
        gate: &AllowAll,
    };
    let tree = Tree::new(limits);
    let packs = [];
    let deps = Deps {
        packs: &packs,
        service,
        cancel,
    };
    call_library_at(&call, Nest::new(deps, &level, 0, 0, &tree)).await
}

/// `on` with no row in its journal, under the default limits.
async fn fresh(
    service: &dyn Service,
    pack: &ValidPack,
    x: Value,
    docs: &ScratchDocs,
) -> LibraryOutcome {
    on(
        service,
        pack,
        "any",
        vec![x],
        docs,
        &MemoryJournal::new(),
        LibraryLimits::default(),
        &CancelToken::new(),
    )
    .await
}

#[tokio::test]
async fn many_calls_into_one_library_start_one_service() {
    let pack = kept();
    let docs = store();
    let sandbox = Counting::new();
    let service = sandbox.serve(service_spec(
        std::slice::from_ref(&pack),
        LibraryLimits::default(),
    ));
    assert_eq!(service.starts(), 0, "nothing starts before the first call");
    for k in 1..=5 {
        let out = fresh(&*service, &pack, Value::Null, &docs).await;
        assert_eq!(out.settled, Ok(json!(k)), "{out:?}");
    }
    assert_eq!(sandbox.services(), 1);
    assert_eq!(service.starts(), 1);
}

/// What a module keeps is seen by a later call in the same service, and
/// is gone in a service started again (a step's next script execution, or
/// after a stop that took the service down).
#[tokio::test]
async fn memory_is_a_cache_seen_while_the_service_lives() {
    let pack = kept();
    let docs = store();
    let sandbox = Counting::new();
    let spec = service_spec(std::slice::from_ref(&pack), LibraryLimits::default());
    let service = sandbox.serve(spec.clone());
    assert_eq!(
        fresh(&*service, &pack, json!("get"), &docs).await.settled,
        Ok(json!({"n": 0}))
    );
    let journal = MemoryJournal::new();
    let cancel = CancelToken::new();
    let limits = LibraryLimits::default();
    let maybe = on(
        &*service,
        &pack,
        "maybe",
        vec![],
        &docs,
        &journal,
        limits,
        &cancel,
    )
    .await;
    assert_eq!(maybe.settled, Ok(json!(1)), "the cache is seen");
    let count = on(
        &*service,
        &pack,
        "count",
        vec![],
        &docs,
        &journal,
        limits,
        &cancel,
    )
    .await;
    assert_eq!(count.settled, Ok(json!(1)), "so is the count");
    let again = sandbox.serve(spec);
    let maybe = on(
        &*again,
        &pack,
        "maybe",
        vec![],
        &docs,
        &journal,
        limits,
        &cancel,
    )
    .await;
    assert_eq!(maybe.settled, Ok(Value::Null), "a new service is cold");
}

/// A call that throws, or never settles, ends alone: the next call runs
/// in the same service and sees what it kept.
#[tokio::test]
async fn a_call_that_throws_leaves_the_service_up() {
    let pack = kept();
    let docs = store();
    let service = Counting::new().serve(service_spec(
        std::slice::from_ref(&pack),
        LibraryLimits::default(),
    ));
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        Ok(json!(1))
    );
    let thrown = fresh(&*service, &pack, json!("throw"), &docs).await;
    assert_eq!(thrown.end, LibraryEnd::Threw, "{thrown:?}");
    let hung = fresh(&*service, &pack, json!("hang"), &docs).await;
    assert_eq!(hung.end, LibraryEnd::Threw, "{hung:?}");
    assert!(
        hung.settled.unwrap_err().message.contains("never settles"),
        "a body that never settles ends its call"
    );
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        Ok(json!(4))
    );
    assert_eq!(service.starts(), 1);
}

/// A call that runs out of its host calls, or of CPU, or is cancelled,
/// takes the service down: it ends with that limit's error, and the next
/// call starts the service again, cold, and answers.
#[tokio::test]
async fn a_call_that_runs_out_or_is_cancelled_restarts_the_service_cold() {
    let pack = kept();
    let docs = store();
    let service = Counting::over(sandbox().with_clock(Arc::new(Tick))).serve(service_spec(
        std::slice::from_ref(&pack),
        LibraryLimits::default(),
    ));
    let cancel = CancelToken::new();
    let journal = MemoryJournal::new();
    let counted = |n: i64| Ok(json!(n));
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        counted(1)
    );
    // Its host calls.
    let two = LibraryLimits(Limits {
        max_calls: 2,
        ..Limits::default()
    });
    let out = on(
        &*service,
        &pack,
        "any",
        vec![json!("spend")],
        &docs,
        &journal,
        two,
        &cancel,
    )
    .await;
    assert_eq!(
        out.end,
        LibraryEnd::OutOfCompute(ErrorKind::CallLimit),
        "{out:?}"
    );
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        counted(1)
    );
    assert_eq!(service.starts(), 2);
    // Its CPU.
    let short = LibraryLimits(Limits {
        cpu_ms: 50,
        ..Limits::default()
    });
    let out = on(
        &*service,
        &pack,
        "any",
        vec![json!("spin")],
        &docs,
        &journal,
        short,
        &cancel,
    )
    .await;
    assert_eq!(
        out.end,
        LibraryEnd::OutOfCompute(ErrorKind::CpuLimit),
        "{out:?}"
    );
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        counted(1)
    );
    assert_eq!(service.starts(), 3);
    // A cancel.
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let out = on(
        &*service,
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &journal,
        LibraryLimits::default(),
        &cancelled,
    )
    .await;
    assert_eq!(out.end, LibraryEnd::Cancelled, "{out:?}");
    assert_eq!(
        fresh(&*service, &pack, Value::Null, &docs).await.settled,
        counted(2)
    );
}

/// A step made again: its first call's outcome is journaled (the run
/// answers it from its row and invokes nothing), and its second is made
/// again against a cold service over the rows its first attempt left.
/// The library that keeps its contract (it reads what it needs every
/// call) answers as it did; one whose answer is its memory answers
/// otherwise, silently; one whose memory changed its inner calls ends
/// `replay_diverged` at the first row it no longer matches.
#[tokio::test]
async fn a_step_made_again_replays_as_its_library_keeps_the_contract() {
    let pack = kept();
    let limits = LibraryLimits::default();
    let cancel = CancelToken::new();
    let sandbox = Counting::new();
    let spec = service_spec(std::slice::from_ref(&pack), limits);

    // Keeps the contract: `read` reads every call.
    let docs = store();
    let first = sandbox.serve(spec.clone());
    let (j1, j2) = (MemoryJournal::new(), MemoryJournal::new());
    let a = on(
        &*first,
        &pack,
        "any",
        vec![json!("read")],
        &docs,
        &j1,
        limits,
        &cancel,
    )
    .await;
    let b = on(
        &*first,
        &pack,
        "any",
        vec![json!("read")],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    let again = sandbox.serve(spec.clone());
    let b2 = on(
        &*again,
        &pack,
        "any",
        vec![json!("read")],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    assert_eq!((a.settled.clone(), b2.settled), (a.settled, b.settled));

    // Its answer is its memory: the count.
    let first = sandbox.serve(spec.clone());
    let (j1, j2) = (MemoryJournal::new(), MemoryJournal::new());
    let _ = on(
        &*first,
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &j1,
        limits,
        &cancel,
    )
    .await;
    let b = on(
        &*first,
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    let again = sandbox.serve(spec.clone());
    let b2 = on(
        &*again,
        &pack,
        "any",
        vec![Value::Null],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    assert_eq!((b.settled, b2.settled), (Ok(json!(2)), Ok(json!(1))));

    // Its memory changed its inner calls: the second call's first attempt
    // wrote from the cache, and cold it reads first.
    let docs = store();
    let first = sandbox.serve(spec.clone());
    let (j1, j2) = (MemoryJournal::new(), MemoryJournal::new());
    let _ = on(
        &*first,
        &pack,
        "any",
        vec![json!("get")],
        &docs,
        &j1,
        limits,
        &cancel,
    )
    .await;
    let b = on(
        &*first,
        &pack,
        "any",
        vec![json!("write")],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    assert!(b.settled.is_ok(), "{b:?}");
    let again = sandbox.serve(spec);
    let b2 = on(
        &*again,
        &pack,
        "any",
        vec![json!("write")],
        &docs,
        &j2,
        limits,
        &cancel,
    )
    .await;
    assert_eq!(b2.end, LibraryEnd::Diverged, "{b2:?}");
    assert_eq!(b2.settled.unwrap_err().code, "replay_diverged");
}
