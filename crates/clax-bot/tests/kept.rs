//! Long-lived state (`kept`): runs started on a state, the snapshot each
//! script step begins with, `kept.update`'s two host calls through the
//! journal, their replay after a crash at each point, and the checks and
//! refusals of the Pack API reference's 13.5 and 13.8.

use crate::common::*;
use clax_bot::run::CrashPoint;
use clax_bot::{Next, Wait};
use clax_bot_sandbox::{CancelToken, Host, Limits, Sandbox, Script, ScriptOutcome};
use clax_store::app_data::shim::Docs;
use clax_store::app_data::{KeptPin, KeptWrite, WriteCtx};
use clax_store::bot_runs::{DriverId, NewRun, RequestKind, RunStatus, Step, StepKind};
use clax_store::credits::KeySource;
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The state the tests' runs are started on.
const STATE: &str = "triage/c1";

/// A thread run of the owner's on the artifact's thread `thread`,
/// started on its long-lived state `name`.
fn kept_run_on(env: &Env, name: &str, thread: &str) -> String {
    let bindings = clax_bot::kept::bindings(&env.aid, "", name, Vec::new()).unwrap();
    env.store
        .create_run_exclusive_bound(
            &clax_bot::run::bot_ctx(OWNER),
            NewRun {
                artifact_id: env.aid.clone(),
                person: OWNER.into(),
                request: RequestKind::Thread,
                thread_ids: vec![thread.to_string()],
                model: "claude-sonnet-5-5".into(),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
            &bindings,
        )
        .unwrap()
        .unwrap()
        .id
}

fn kept_run(env: &Env) -> String {
    kept_run_on(env, STATE, &env.t1)
}

/// Commits `part` of state `name` to `json` as another writer would,
/// pinned to the part as it is.
fn commit(env: &Env, name: &str, part: &str, json: &str) {
    let data = Docs::of(&env.store)
        .data(&clax_core::ArtifactId::parse(&env.aid).unwrap())
        .unwrap();
    let now = data.kept_read(name, Some(&[part.to_string()])).unwrap();
    let pin = now
        .first()
        .map_or(KeptPin::Absent, |p| KeptPin::At(p.version));
    data.kept_commit(
        &WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON),
        name,
        vec![KeptWrite {
            part: part.into(),
            pin,
            value: Some(json.into()),
        }],
    )
    .unwrap();
}

/// Every part of state `name`: its value and version.
fn parts(env: &Env, name: &str) -> Vec<(String, Value, u64)> {
    Docs::of(&env.store)
        .data(&clax_core::ArtifactId::parse(&env.aid).unwrap())
        .unwrap()
        .kept_read(name, None)
        .unwrap()
        .into_iter()
        .map(|p| (p.part, serde_json::from_str(&p.json).unwrap(), p.version))
        .collect()
}

/// The value and version of `part` of state `name`.
fn part(env: &Env, name: &str, part: &str) -> (Value, u64) {
    parts(env, name)
        .into_iter()
        .find(|(p, _, _)| p == part)
        .map(|(_, v, n)| (v, n))
        .unwrap_or_else(|| panic!("no part {part}"))
}

fn steps(env: &Env, run: &str) -> Vec<Step> {
    env.store.run_with_steps(run).unwrap().unwrap().1
}

/// The payload of run `run`'s one committed script step.
fn script_payload(env: &Env, run: &str) -> Value {
    let steps = steps(env, run);
    let scripts: Vec<&Step> = steps
        .iter()
        .filter(|s| s.kind == StepKind::Script)
        .collect();
    assert_eq!(scripts.len(), 1, "{steps:?}");
    scripts[0].payload.clone().unwrap()
}

/// Queues the turns of a run that runs `code` once and finishes.
fn one_script(env: &Env, code: &str) {
    env.api.push(env.script_turn("tu_1", "Script", code));
    env.api.push(finish_turn("done"));
}

/// Drives `run` to its end with a driver of its own.
async fn finish(env: &Env, run: &str) -> RunStatus {
    let deps = env.deps();
    let outcomes = env.drive(&deps, run, &DriverId::mint()).await;
    match outcomes.last().unwrap().next {
        Next::Done(status) => status,
        other => panic!("the run did not end: {other:?}"),
    }
}

/// A sandbox that runs `code` in place of the script it is given.
pub(crate) struct Another {
    pub(crate) sandbox: Arc<dyn Sandbox>,
    pub(crate) code: String,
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

/// Runs `run`'s first script step with `sandbox` until the script has
/// returned, and stops the tick there as if its process died: nothing
/// of the step is committed.
async fn crash_in_the_script(env: &Env, run: &str, sandbox: Arc<dyn Sandbox>) {
    let mut deps = env.deps_with(sandbox);
    let fired = Arc::new(AtomicBool::new(false));
    deps.crash = Some(Arc::new(move |p| {
        p == CrashPoint::BeforeCommit {
            step: 2,
            kind: StepKind::Script,
        } && !fired.swap(true, Ordering::SeqCst)
    }));
    let outcomes = env.drive(&deps, run, &DriverId::mint()).await;
    assert_eq!(
        outcomes.last().unwrap().next,
        Next::Waiting(Wait::Crashed),
        "{outcomes:?}"
    );
    // The dead driver's claim lapses.
    env.clock.advance(61);
}

/// The script the crash tests run: what `kept` held when it began, and
/// one update that appends to `seen`, logging each call of its function.
const APPEND: &str = r#"
const began = kept.seen;
const after = await kept.update("seen", (s) => { console.log("fn"); return [...(s ?? []), 2]; });
return { began, after };
"#;

/// The calls of `fn` the committed attempt made, from its logs.
fn fn_calls(payload: &Value) -> usize {
    payload["outcome"]["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| *l == "fn")
        .count()
}

/// A run started on a state sees its committed parts in a frozen
/// snapshot; an update commits at once and answers what it committed,
/// while the script's snapshot stays as it began; the step keeps the
/// state's name and the parts' versions it began with, read and
/// committed, and no value; and a later run on the state sees the
/// update.
#[tokio::test]
async fn a_run_sees_committed_parts_and_a_later_run_sees_its_update() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    let (_, v1) = part(&env, STATE, "seen");
    one_script(
        &env,
        r#"
        const before = kept.seen;
        let frozen;
        try { kept.seen.push(3); frozen = false; } catch (e) { frozen = e instanceof TypeError; }
        const after = await kept.update("seen", (s) => [...(s ?? []), 2]);
        return { before, after, still: kept.seen, keys: Object.keys(kept), frozen, clax: typeof clax.kept };
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"before": [1], "after": [1, 2], "still": [1], "keys": ["seen"],
               "frozen": true, "clax": "undefined"}),
        "{payload}"
    );
    let (seen, v2) = part(&env, STATE, "seen");
    assert_eq!(seen, json!([1, 2]));
    assert!(v2 > v1);
    assert_eq!(
        payload["kept"],
        json!({
            "name": STATE,
            "began": [{"part": "seen", "version": v1}],
            "read": [{"part": "seen", "version": v1}],
            "committed": [{"part": "seen", "version": v2}],
        })
    );
    // The journal holds the two host calls at their own places.
    let journal: Vec<String> = env
        .store
        .bot_calls(&run, 2)
        .unwrap()
        .iter()
        .map(|c| c.op().to_string())
        .collect();
    assert_eq!(journal, ["kept.read", "kept.commit"]);
    assert_eq!(env.store.step_kept(&run, 2).unwrap(), None, "cleared");

    // A later run on the state sees what the first committed; one on
    // another state sees nothing.
    one_script(&env, "return { seen: kept.seen, keys: Object.keys(kept) };");
    let later = kept_run(&env);
    assert_eq!(finish(&env, &later).await, RunStatus::Finished);
    assert_eq!(
        script_payload(&env, &later)["outcome"]["value"],
        json!({"seen": [1, 2], "keys": ["seen"]})
    );
    one_script(&env, "return Object.keys(kept);");
    let other = kept_run_on(&env, "elsewhere", &env.t1);
    assert_eq!(finish(&env, &other).await, RunStatus::Finished);
    assert_eq!(script_payload(&env, &other)["outcome"]["value"], json!([]));
}

/// A run not started on a state has no global `kept`, and no `clax.kept`.
#[tokio::test]
async fn a_run_without_a_state_has_no_kept() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    one_script(
        &env,
        "return [typeof kept, typeof globalThis.kept, typeof clax.kept];",
    );
    let run = env.run();
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!(["undefined", "undefined", "undefined"])
    );
    assert!(payload.get("kept").is_none(), "{payload}");
}

/// Two runs taking the first item of a queue they share each get a
/// different one: the other's commit lands between this run's read and
/// its commit, which answers `conflict`, so `fn` is called again with
/// the fresh values and both commits stand. A commit by the other to a
/// part this run does not name never conflicts with it.
#[tokio::test]
async fn runs_on_one_part_take_turns_and_on_different_parts_never_meet() {
    let env = Env::new().await;
    commit(&env, STATE, "queue", r#"["a","b","c"]"#);
    // The other run claims "a" between this one's read and its commit.
    env.host.lock().kept_between.push_back((
        STATE.into(),
        "queue".into(),
        Some(r#"["b","c"]"#.into()),
    ));
    one_script(
        &env,
        r#"
        let tries = 0;
        const [queue, claims] = await kept.update(["queue", "claims"], ([queue, claims]) => {
          tries++;
          const [next, ...rest] = queue ?? [];
          return [rest, { ...(claims ?? {}), [next]: "me" }];
        });
        return { tries, queue, claims, began: kept.queue };
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"tries": 2, "queue": ["c"], "claims": {"b": "me"}, "began": ["a", "b", "c"]})
    );
    assert_eq!(part(&env, STATE, "queue").0, json!(["c"]));
    assert_eq!(part(&env, STATE, "claims").0, json!({"b": "me"}));
    let journal: Vec<(String, bool)> = env
        .store
        .bot_calls(&run, 2)
        .unwrap()
        .iter()
        .map(|c| (c.op().to_string(), c.ok()))
        .collect();
    assert_eq!(
        journal,
        [
            ("kept.read".to_string(), true),
            ("kept.commit".to_string(), false),
            ("kept.read".to_string(), true),
            ("kept.commit".to_string(), true),
        ]
    );
    assert_eq!(payload["kept"]["read"].as_array().unwrap().len(), 4);
    assert_eq!(payload["kept"]["committed"].as_array().unwrap().len(), 2);

    // Different parts: the other's commit lands in between, and this
    // run's commit is made at once.
    env.host
        .lock()
        .kept_between
        .push_back((STATE.into(), "elsewhere".into(), Some("true".into())));
    one_script(
        &env,
        r#"
        let tries = 0;
        await kept.update("seen", (s) => { tries++; return [...(s ?? []), 1]; });
        return tries;
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    assert_eq!(script_payload(&env, &run)["outcome"]["value"], json!(1));
    assert_eq!(part(&env, STATE, "elsewhere").0, json!(true));
    assert_eq!(part(&env, STATE, "seen").0, json!([1]));
}

/// A crash before the step's first call: the step executed again begins
/// with the snapshot its first attempt was given, though the state
/// changed since, and its read sees the state as it is now.
#[tokio::test]
async fn a_step_run_again_after_a_crash_before_its_read_keeps_its_snapshot() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    one_script(&env, APPEND);
    let run = kept_run(&env);
    let quiet: Arc<dyn Sandbox> = Arc::new(Another {
        sandbox: env.sandbox.clone(),
        code: "return kept.seen;".into(),
    });
    crash_in_the_script(&env, &run, quiet).await;
    assert!(env.store.bot_calls(&run, 2).unwrap().is_empty());
    commit(&env, STATE, "seen", "[9]");
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"began": [1], "after": [9, 2]})
    );
    assert_eq!(fn_calls(&payload), 1);
    assert_eq!(part(&env, STATE, "seen").0, json!([9, 2]));
}

/// A read whose journal row cannot be written is never answered: the
/// update rejects `internal` and nothing is committed, so the attempt
/// cannot commit what a step executed again would read otherwise; that
/// step reads again and commits once.
#[tokio::test]
async fn a_read_that_cannot_be_journaled_is_not_answered() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    let (_, v1) = part(&env, STATE, "seen");
    one_script(&env, APPEND);
    let run = kept_run(&env);
    env.store
        .set_record_fault(Some(Arc::new(|e: &clax_store::bot_runs::CallEntry| {
            e.op() == "kept.read"
        })));
    crash_in_the_script(&env, &run, env.sandbox.clone()).await;
    env.store.set_record_fault(None);
    assert!(env.store.bot_calls(&run, 2).unwrap().is_empty());
    assert_eq!(
        part(&env, STATE, "seen"),
        (json!([1]), v1),
        "nothing committed"
    );
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"began": [1], "after": [1, 2]})
    );
    assert_eq!(fn_calls(&payload), 1);
    assert_eq!(part(&env, STATE, "seen").0, json!([1, 2]));
}

/// Ticks `run` until it ends, a tick that fails (the step left open, to
/// be begun again) counted: the outcome, and how many ticks failed.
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

/// A commit whose write landed and whose journal row could not be
/// written is never answered to the script, as a failure or at all: the
/// attempt is abandoned, the step executed again makes the commit again
/// under its key, the artifact's store answers what it answered, and the
/// script is answered the committed value. One write.
#[tokio::test]
async fn a_commit_whose_row_fails_after_its_write_is_answered_as_committed() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    one_script(
        &env,
        r#"
        try { const after = await kept.update("seen", (s) => [...s, 2]); return { after }; }
        catch (e) { return { caught: e.code }; }
        "#,
    );
    let run = kept_run(&env);
    let fired = Arc::new(AtomicBool::new(false));
    env.store.set_journal_fault(Some(Arc::new(
        move |e: &clax_store::bot_runs::CallEntry| {
            e.op() == "kept.commit" && !fired.swap(true, Ordering::SeqCst)
        },
    )));
    let (status, failed) = finish_through_failures(&env, &run).await;
    env.store.set_journal_fault(None);
    assert_eq!((status, failed), (RunStatus::Finished, 1));
    let payload = script_payload(&env, &run);
    assert_eq!(payload["outcome"]["value"], json!({"after": [1, 2]}));
    let (seen, v) = part(&env, STATE, "seen");
    assert_eq!(seen, json!([1, 2]), "written once");
    let rows: Vec<(String, bool)> = env
        .store
        .bot_calls(&run, 2)
        .unwrap()
        .iter()
        .map(|c| (c.op().to_string(), c.ok()))
        .collect();
    assert_eq!(
        rows,
        [("kept.read".into(), true), ("kept.commit".into(), true)]
    );
    assert_eq!(
        payload["kept"]["committed"],
        json!([{"part": "seen", "version": v}])
    );
}

/// A right revoked between a commit's write and its journal row leaves
/// the commit answered as committed; the next call is `forbidden`.
#[tokio::test]
async fn a_right_revoked_after_a_write_answers_the_write_and_refuses_the_next_call() {
    let env = Env::new().await;
    env.host.lock().revoke_after_write = true;
    one_script(
        &env,
        r#"
        const first = await kept.update("a", () => 1);
        try { await kept.update("b", () => 2); return { first, second: "wrote" }; }
        catch (e) { return { first, second: e.code }; }
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    assert_eq!(
        script_payload(&env, &run)["outcome"]["value"],
        json!({"first": 1, "second": "forbidden"})
    );
    assert_eq!(part(&env, STATE, "a").0, json!(1));
    assert_eq!(parts(&env, STATE).len(), 1);
}

/// A commit that landed, whose journal row was lost, and whose run lost
/// its right before the step was made again: the snapshot kept with the
/// step may no longer be read, so the run ends `failed` with `forbidden`
/// before its script runs again (reference 13.8); the commit stands,
/// written once, and is not made or answered again.
#[tokio::test]
async fn a_commit_that_landed_stands_when_its_right_is_revoked_before_the_step_is_made_again() {
    let env = Env::new().await;
    one_script(
        &env,
        r#"
        const first = await kept.update("a", () => 1);
        try { await kept.update("b", () => 2); return { first, second: "wrote" }; }
        catch (e) { return { first, second: e.code }; }
        "#,
    );
    let run = kept_run(&env);
    let first_only: Arc<dyn Sandbox> = Arc::new(Another {
        sandbox: env.sandbox.clone(),
        code: r#"await kept.update("a", () => 1); return 0;"#.into(),
    });
    crash_in_the_script(&env, &run, first_only).await;
    let (_, v) = part(&env, STATE, "a");
    let db = clax_core::Home::at(env._dir.path().join("ax")).db_path();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(HANG).unwrap();
    let gone = c
        .execute(
            "DELETE FROM bot_calls WHERE run_id = ?1 AND op = 'kept.commit'",
            rusqlite::params![run],
        )
        .unwrap();
    assert_eq!(gone, 1);
    drop(c);
    env.host.lock().kept_refused.push(OWNER.into());
    assert_eq!(finish(&env, &run).await, RunStatus::Failed);
    assert_eq!(env.run_row(&run).reason.as_deref(), Some("forbidden"));
    assert_eq!(part(&env, STATE, "a"), (json!(1), v), "written once");
    assert_eq!(parts(&env, STATE).len(), 1);
    // The script did not run again: its commit was not made again.
    assert!(
        !env.store
            .bot_calls(&run, 2)
            .unwrap()
            .iter()
            .any(|c| c.op() == "kept.commit")
    );
}

/// A snapshot read that fails for a while (the store busy) fails the
/// tick and is made again; it does not end the run.
#[tokio::test]
async fn a_snapshot_read_that_fails_for_a_while_is_made_again() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    env.host.lock().fail_next.insert(
        "kept.read".into(),
        clax_bot::host::host_error(&clax_core::CoreError::ReadTimeout),
    );
    one_script(&env, "return kept.seen;");
    let run = kept_run(&env);
    let (status, failed) = finish_through_failures(&env, &run).await;
    assert_eq!((status, failed), (RunStatus::Finished, 1));
    assert_eq!(script_payload(&env, &run)["outcome"]["value"], json!([1]));
}

/// A state whose snapshot, as the script is handed it, is at least the
/// script's whole memory ends the run `kept_too_large` before the script
/// runs, naming the state's size.
#[tokio::test]
async fn a_state_the_script_cannot_hold_ends_the_run_naming_its_size() {
    let env = Env::new().await;
    env.set(|s| s.script_memory_mib = 1);
    let big = format!("\"{}\"", "x".repeat(60_000));
    for i in 0..20 {
        commit(&env, STATE, &format!("p{i}"), &big);
    }
    one_script(&env, "return 1;");
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Failed);
    assert_eq!(
        env.run_row(&run).reason.as_deref(),
        Some(clax_bot::kept::CODE_KEPT_TOO_LARGE)
    );
}

/// A crash between the read and the commit (the read journaled, the
/// commit not made): the step executed again is answered the read from
/// the journal, calls `fn` as often with the same values, and commits
/// once.
#[tokio::test]
async fn a_step_run_again_after_a_crash_between_read_and_commit_commits_once() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    let (_, v1) = part(&env, STATE, "seen");
    one_script(&env, APPEND);
    let run = kept_run(&env);
    // The dying attempt's commit is never made, and its refusal never
    // journaled: as if the process died between the two calls.
    env.host.lock().fail_next.insert(
        "kept.commit".into(),
        clax_bot_sandbox::HostError::new("internal", "the process died"),
    );
    env.store
        .set_record_fault(Some(Arc::new(|e: &clax_store::bot_runs::CallEntry| {
            e.op() == "kept.commit"
        })));
    crash_in_the_script(&env, &run, env.sandbox.clone()).await;
    env.store.set_record_fault(None);
    let ops: Vec<String> = env
        .store
        .bot_calls(&run, 2)
        .unwrap()
        .iter()
        .map(|c| c.op().to_string())
        .collect();
    assert_eq!(ops, ["kept.read"]);
    assert_eq!(part(&env, STATE, "seen"), (json!([1]), v1));
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"began": [1], "after": [1, 2]})
    );
    assert_eq!(fn_calls(&payload), 1);
    let (seen, v2) = part(&env, STATE, "seen");
    assert_eq!(seen, json!([1, 2]));
    let commits = env
        .host
        .lock()
        .writes
        .iter()
        .filter(|w| w.op == "kept.commit")
        .count();
    assert_eq!(commits, 1);
    assert_eq!(
        payload["kept"]["committed"],
        json!([{"part": "seen", "version": v2}])
    );
}

/// A crash after the commit landed and before its journal row: the step
/// executed again makes the same commit under the same operation ID,
/// which the artifact's store answers as it answered and writes nothing
/// more.
#[tokio::test]
async fn a_step_run_again_after_a_crash_after_its_commit_writes_nothing_twice() {
    let env = Env::new().await;
    commit(&env, STATE, "seen", "[1]");
    one_script(&env, APPEND);
    let run = kept_run(&env);
    crash_in_the_script(&env, &run, env.sandbox.clone()).await;
    let (seen, v2) = part(&env, STATE, "seen");
    assert_eq!(seen, json!([1, 2]));
    // The commit's row is lost, as a crash before it was written loses
    // it.
    let db = clax_core::Home::at(env._dir.path().join("ax")).db_path();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(HANG).unwrap();
    let gone = c
        .execute(
            "DELETE FROM bot_calls WHERE run_id = ?1 AND op = 'kept.commit'",
            rusqlite::params![run],
        )
        .unwrap();
    assert_eq!(gone, 1);
    drop(c);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(
        payload["outcome"]["value"],
        json!({"began": [1], "after": [1, 2]})
    );
    assert_eq!(fn_calls(&payload), 1);
    assert_eq!(
        part(&env, STATE, "seen"),
        (json!([1, 2]), v2),
        "written once"
    );
    assert_eq!(
        payload["kept"]["committed"],
        json!([{"part": "seen", "version": v2}])
    );
}

/// A run whose right to the state is revoked: a commit planned before
/// the revoke is refused `forbidden` inside its transaction and writes
/// nothing, what the run committed before stands, and the next script
/// step, whose snapshot may no longer be read, ends the run `failed`
/// with `forbidden` before its script runs.
#[tokio::test]
async fn a_revoked_right_refuses_the_next_call_and_what_was_committed_stands() {
    let env = Env::new().await;
    env.host.lock().kept_revoke_at_commit = false;
    env.api.push(env.script_turn(
        "tu_1",
        "First",
        r#"
        await kept.update("a", () => 1);
        return "ok";
        "#,
    ));
    env.api.push(env.script_turn(
        "tu_2",
        "Second",
        r#"
        try { await kept.update("b", () => 2); return "wrote"; }
        catch (e) { return [e.code, e.message]; }
        "#,
    ));
    env.api
        .push(env.script_turn("tu_3", "Third", "return kept.a;"));
    env.api.push(finish_turn("done"));
    let run = kept_run(&env);
    // Revoked by the time the second script's commit is planned.
    let deps = env.deps();
    let driver = DriverId::mint();
    for _ in 0..3 {
        // The first turn, the first script, the second turn.
        env.tick(&deps, &run, &driver).await;
    }
    env.host.lock().kept_revoke_at_commit = true;
    let outcomes = env.drive(&deps, &run, &driver).await;
    assert_eq!(
        outcomes.last().unwrap().next,
        Next::Done(RunStatus::Failed),
        "{outcomes:?}"
    );
    let steps = steps(&env, &run);
    let second = steps[3].payload.as_ref().unwrap();
    assert_eq!(second["outcome"]["value"][0], "forbidden", "{second}");
    assert_eq!(parts(&env, STATE).len(), 1, "b was not written");
    assert_eq!(part(&env, STATE, "a").0, json!(1), "a stands");
    assert_eq!(env.run_row(&run).reason.as_deref(), Some("forbidden"));
}

/// Each refusal of 13.5 a script can meet, each the code `kept.update`
/// rejects with: more parts than one batch of the store takes
/// (`invalid_args`, from the host), a value over a part's size
/// (`invalid`, from the sandbox), and the store's quota
/// (`quota_exceeded`), with nothing written by any.
#[tokio::test]
async fn kept_updates_are_refused_with_the_references_codes() {
    let env = Env::new().await;
    // The artifact's quota, full of parts but one: the next part made
    // is one too many.
    let data = Docs::of(&env.store)
        .data(&clax_core::ArtifactId::parse(&env.aid).unwrap())
        .unwrap();
    let max = usize::try_from(clax_store::docs::MAX_DOCS).unwrap();
    let batch = clax_store::docs::MAX_BATCH;
    for start in (0..max).step_by(batch) {
        let writes = (start..max.min(start + batch))
            .map(|i| KeptWrite {
                part: format!("p{i}"),
                pin: KeptPin::Absent,
                value: Some("0".into()),
            })
            .collect();
        data.kept_commit(
            &WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON),
            "full",
            writes,
        )
        .unwrap();
    }
    let too_many: Vec<String> = (0..=batch).map(|i| format!("\"q{i}\"")).collect();
    let code = format!(
        r#"
        const code = async (f) => {{ try {{ await f(); return "ok"; }} catch (e) {{ return e.code; }} }};
        return {{
          many: await code(() => kept.update([{}], (vs) => vs.map(() => 1))),
          big: await code(() => kept.update("big", () => "x".repeat(70000))),
          quota: await code(() => kept.update("new", () => 1)),
          fits: await code(() => kept.update("p0", () => 1)),
        }};
        "#,
        too_many.join(",")
    );
    one_script(&env, &code);
    let run = kept_run_on(&env, "full", &env.t1);
    env.set(|s| s.script_cpu_ms = 600_000);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    assert_eq!(
        script_payload(&env, &run)["outcome"]["value"],
        json!({"many": "invalid_args", "big": "invalid", "quota": "quota_exceeded", "fits": "ok"})
    );
    let names: Vec<String> = parts(&env, "full").into_iter().map(|p| p.0).collect();
    assert_eq!(names.len(), max);
    assert!(!names.iter().any(|n| n == "big" || n == "new"));
}

/// The script's call limit counts both host calls of an update: an
/// update whose next try the calls left cannot cover rejects `conflict`
/// instead of making it, and the call after an update that used the
/// last two ends the script, its commit standing.
#[tokio::test]
async fn the_call_limit_counts_both_host_calls() {
    let env = Env::new().await;
    env.set(|s| s.script_max_calls = 3);
    commit(&env, STATE, "seen", "[1]");
    // A conflict on the first try leaves one call: too few for another.
    env.host
        .lock()
        .kept_between
        .push_back((STATE.into(), "seen".into(), Some("[5]".into())));
    one_script(
        &env,
        r#"
        await clax.files.list();
        let tries = 0;
        try { await kept.update("seen", (s) => { tries++; return [...s, 2]; }); return "wrote"; }
        catch (e) { return [e.code, tries]; }
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    assert_eq!(
        script_payload(&env, &run)["outcome"]["value"],
        json!(["conflict", 1])
    );
    assert_eq!(part(&env, STATE, "seen").0, json!([5]));

    // Two calls: the update makes both, and the script's next call is
    // past the limit.
    env.set(|s| s.script_max_calls = 2);
    one_script(
        &env,
        r#"
        await kept.update("seen", (s) => [...s, 6]);
        await clax.files.list();
        return "past the limit";
        "#,
    );
    let run = kept_run(&env);
    assert_eq!(finish(&env, &run).await, RunStatus::Finished);
    let payload = script_payload(&env, &run);
    assert_eq!(payload["outcome"]["value"], Value::Null, "{payload}");
    assert!(payload["outcome"]["error"].is_object(), "{payload}");
    assert_eq!(
        part(&env, STATE, "seen").0,
        json!([5, 6]),
        "the commit stands"
    );
}
