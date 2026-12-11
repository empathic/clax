//! The landed-write rule for ClaxBot's own document writes (`db.*`), on
//! the fake host: once a write has landed in the artifact's store,
//! nothing answers or journals a failure for its call and nothing writes
//! it again (`clax_store::landed::app_write`). A failure after the write
//! (its journal row, a right revoked, a crash before the step committed)
//! ends in the call's success answer, and the document is written once.

use crate::common::*;
use clax_bot::run::CrashPoint;
use clax_bot::{Next, Wait};
use clax_bot_sandbox::{CancelToken, Host, Limits, Sandbox, Script, ScriptOutcome};
use clax_core::ArtifactId;
use clax_core::db::{Caller, Level};
use clax_store::app_data::shim::Docs;
use clax_store::bot_runs::{DriverId, RunStatus, StepKind};
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A sandbox that runs `code` in place of the script it is given.
struct Another {
    sandbox: Arc<dyn Sandbox>,
    code: String,
}

#[async_trait::async_trait]
impl Sandbox for Another {
    async fn run(
        &self,
        script: &Script,
        host: &dyn Host,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> ScriptOutcome {
        let other = Script {
            code: self.code.clone(),
            ..script.clone()
        };
        self.sandbox.run(&other, host, limits, cancel).await
    }
}

/// The script the tests run: a first write, then a second, each failure
/// caught and returned.
const TWO_WRITES: &str = r#"
const first = await clax.db.set("notes", "a", {n: 1}, {});
try { const second = await clax.db.set("notes", "b", {n: 2}, {}); return { first: first.version, second: second.version }; }
catch (e) { return { first: first.version, second: e.code }; }
"#;

/// The version of document `path` of the test's artifact, if it exists.
fn version(env: &Env, path: &str) -> Option<u64> {
    Docs::of(&env.store)
        .doc_get(
            &ArtifactId::parse(&env.aid).unwrap(),
            path,
            &Caller::new(Level::Owner, None),
        )
        .unwrap()
        .map(|d| d.version)
}

/// The value the run's one committed script step returned.
fn script_value(env: &Env, run: &str) -> Value {
    let (_, steps) = env.store.run_with_steps(run).unwrap().unwrap();
    let script = steps
        .iter()
        .find(|s| s.kind == StepKind::Script)
        .expect("a script step");
    script.payload.as_ref().unwrap()["outcome"]["value"].clone()
}

/// The `db.set` rows of the run's script step: whether each succeeded.
fn set_rows(env: &Env, run: &str) -> Vec<bool> {
    env.store
        .bot_calls(run, 2)
        .unwrap()
        .iter()
        .filter(|c| c.op() == "db.set")
        .map(|c| c.ok())
        .collect()
}

/// Ticks `run` until it ends, counting the ticks that failed.
async fn finish_through_failures(env: &Env, run: &str) -> (RunStatus, usize) {
    let deps = env.deps();
    let driver = DriverId::mint();
    let mut failed = 0;
    for _ in 0..50 {
        match env.try_tick(&deps, run, &driver, None).await {
            Ok(o) => match o.next {
                Next::Done(status) => return (status, failed),
                Next::Runnable => {}
                other => panic!("the run waits: {other:?}"),
            },
            Err(_) => failed += 1,
        }
    }
    panic!("the run did not end in 50 ticks");
}

/// A write whose journal row cannot be written after it landed: the
/// script is never answered a failure; the step is executed again, the
/// call answered from the artifact store's record, and the document is
/// written once.
#[tokio::test]
async fn a_db_write_whose_row_fails_after_it_landed_is_answered_as_written() {
    let env = Env::new().await;
    env.api.push(env.script_turn(
        "tu_1",
        "Write",
        r#"try { const w = await clax.db.set("notes", "a", {n: 1}, {}); return { version: w.version }; }
           catch (e) { return { caught: e.code }; }"#,
    ));
    env.api.push(finish_turn("done"));
    let run = env.run();
    let fired = Arc::new(AtomicBool::new(false));
    env.store.set_journal_fault(Some(Arc::new(
        move |e: &clax_store::bot_runs::CallEntry| {
            e.op() == "db.set" && !fired.swap(true, Ordering::SeqCst)
        },
    )));
    let (status, failed) = finish_through_failures(&env, &run).await;
    env.store.set_journal_fault(None);
    assert_eq!((status, failed), (RunStatus::Finished, 1));
    assert_eq!(script_value(&env, &run), json!({"version": 1}));
    assert_eq!(version(&env, "notes/a"), Some(1), "written once");
    assert_eq!(set_rows(&env, &run), [true]);
}

/// A right revoked between a write's landing and its journal row: the
/// write is answered as written; the next write is refused `forbidden`.
#[tokio::test]
async fn a_right_revoked_after_a_db_write_landed_answers_the_write() {
    let env = Env::new().await;
    env.host.lock().revoke_after_write = true;
    env.api.push(env.script_turn("tu_1", "Write", TWO_WRITES));
    env.api.push(finish_turn("done"));
    let run = env.run();
    let deps = env.deps();
    let out = env.drive(&deps, &run, &DriverId::mint()).await;
    assert_eq!(out.last().unwrap().next, Next::Done(RunStatus::Finished));
    assert_eq!(
        script_value(&env, &run),
        json!({"first": 1, "second": "forbidden"})
    );
    assert_eq!(version(&env, "notes/a"), Some(1));
    assert_eq!(version(&env, "notes/b"), None);
    assert_eq!(set_rows(&env, &run), [true, false]);
}

/// Two writes that landed, whose rows were lost in a crash before the
/// step committed, and whose run lost its right before the step ran
/// again: each call made again is answered as it landed, never
/// `forbidden`, and writes nothing more.
#[tokio::test]
async fn a_db_write_that_landed_is_answered_after_its_right_is_revoked() {
    let env = Env::new().await;
    env.api.push(env.script_turn("tu_1", "Write", TWO_WRITES));
    env.api.push(finish_turn("done"));
    let run = env.run();
    // Both writes land with their rows, and the tick dies before the
    // step commits.
    let mut deps = env.deps();
    let crashed = Arc::new(AtomicBool::new(false));
    deps.crash = Some(Arc::new(move |p| {
        p == CrashPoint::BeforeCommit {
            step: 2,
            kind: StepKind::Script,
        } && !crashed.swap(true, Ordering::SeqCst)
    }));
    let out = env.drive(&deps, &run, &DriverId::mint()).await;
    assert_eq!(out.last().unwrap().next, Next::Waiting(Wait::Crashed));
    env.clock.advance(61);
    // A store's versions are its own sequence: b's is 2.
    assert_eq!(version(&env, "notes/a"), Some(1));
    assert_eq!(version(&env, "notes/b"), Some(2));
    // Their rows are lost, and the person may no longer write.
    let db = clax_core::Home::at(env._dir.path().join("ax")).db_path();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(HANG).unwrap();
    c.execute(
        "DELETE FROM bot_calls WHERE run_id = ?1 AND op = 'db.set'",
        rusqlite::params![run],
    )
    .unwrap();
    drop(c);
    env.host.lock().readers.push(OWNER.into());
    let out = env.drive(&env.deps(), &run, &DriverId::mint()).await;
    assert_eq!(out.last().unwrap().next, Next::Done(RunStatus::Finished));
    assert_eq!(script_value(&env, &run), json!({"first": 1, "second": 2}));
    assert_eq!(version(&env, "notes/a"), Some(1), "written once");
    assert_eq!(version(&env, "notes/b"), Some(2), "written once");
    assert_eq!(set_rows(&env, &run), [true, true]);
}

/// A write that landed and whose row was lost, its step made again on
/// another path: the same place now asks another write. The store holds
/// the first under the place's operation ID, so the replay ends
/// `replay_diverged` there: nothing is journaled at the place (never a
/// refusal beside a write that landed), and nothing is written again.
#[tokio::test]
async fn a_db_write_made_again_with_other_arguments_ends_the_replay() {
    let env = Env::new().await;
    env.api.push(env.script_turn(
        "tu_1",
        "Write",
        r#"const w = await clax.db.set("notes", "a", {n: 1}, {}); return w.version;"#,
    ));
    env.api.push(finish_turn("done"));
    let run = env.run();
    let fired = Arc::new(AtomicBool::new(false));
    env.store.set_journal_fault(Some(Arc::new(
        move |e: &clax_store::bot_runs::CallEntry| {
            e.op() == "db.set" && !fired.swap(true, Ordering::SeqCst)
        },
    )));
    // The write lands, its row fails, and the attempt is abandoned.
    let (deps, driver) = (env.deps(), DriverId::mint());
    loop {
        match env.try_tick(&deps, &run, &driver, None).await {
            Err(_) => break,
            Ok(o) => assert_eq!(o.next, Next::Runnable),
        }
    }
    env.store.set_journal_fault(None);
    assert_eq!(version(&env, "notes/a"), Some(1));
    // The step made again writes other data at the same place.
    let other = env.deps_with(Arc::new(Another {
        sandbox: env.sandbox.clone(),
        code: r#"const w = await clax.db.set("notes", "a", {n: 2}, {}); return w.version;"#.into(),
    }));
    let out = env.drive(&other, &run, &driver).await;
    assert_eq!(out.last().unwrap().next, Next::Done(RunStatus::Finished));
    assert_eq!(
        set_rows(&env, &run),
        Vec::<bool>::new(),
        "nothing journaled"
    );
    let (_, steps) = env.store.run_with_steps(&run).unwrap().unwrap();
    let script = steps.iter().find(|s| s.kind == StepKind::Script).unwrap();
    let error = script.payload.as_ref().unwrap()["outcome"]["error"].to_string();
    assert!(error.contains("replay_diverged"), "{error}");
    assert_eq!(version(&env, "notes/a"), Some(1), "written once");
}
