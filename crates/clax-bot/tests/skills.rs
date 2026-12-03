//! A pack's skills through a run (`clax_bot::skills`): a run told of a
//! skill reads its text with `clax.skills.read`, from the files kept
//! under the hash its listing names, as a journaled call answered from
//! the journal when its step runs again; a name it was not told of is
//! `not_found`, a withdrawn approval `forbidden`; and a run told of none
//! has no `clax.skills`.

use crate::common::*;
use clax_bot::library::PackPin;
use clax_bot::run::CrashPoint;
use clax_bot::skills::{SKILLS_SURFACE, SkillSource, SkillsProvider, skills_told};
use clax_bot::{Next, Wait};
use clax_bot_sandbox::HostError;
use clax_store::bot_runs::{DriverId, NewRun, RequestKind, RunStatus, Step, StepKind};
use clax_store::credits::KeySource;
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const H1: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const H2: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";

/// The files of a pack `t` whose operations the page answers, with a
/// skill `on-a` about `t.a` whose text is `text`, and a skill `on-b`
/// about `t.b`.
fn files(text: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "pack.json".to_string(),
            r#"{"clax_pack": "1.0", "page": ["a", "b"]}"#.to_string(),
        ),
        (
            "surface.d.ts".to_string(),
            "/** Tests. */\ndeclare const t: {\n  /** A. @read */\n  a(): Promise<Int>;\n  \
             /** B. @read */\n  b(): Promise<Int>;\n};\n"
                .to_string(),
        ),
        (
            "skills/on-a.json".to_string(),
            json!({"description": "How to a.", "about": ["t.a"], "text": text}).to_string(),
        ),
        (
            "skills/on-b.json".to_string(),
            r#"{"description": "How to b.", "about": ["t.b"], "text": "Call b."}"#.to_string(),
        ),
    ])
}

/// What the tests' runs read skills from: kept files by hash, and
/// whether the pack's approval was withdrawn.
#[derive(Default)]
struct Source {
    kept: Mutex<BTreeMap<String, BTreeMap<String, String>>>,
    withdrawn: AtomicBool,
}

impl Source {
    fn keep(&self, hash: &str, files: BTreeMap<String, String>) {
        self.kept.lock().unwrap().insert(hash.to_string(), files);
    }
}

#[async_trait::async_trait]
impl SkillSource for Source {
    async fn files(
        &self,
        hash: &str,
    ) -> Result<Option<(String, BTreeMap<String, String>)>, HostError> {
        Ok(self
            .kept
            .lock()
            .unwrap()
            .get(hash)
            .map(|f| ("t".to_string(), f.clone())))
    }

    async fn check(
        &self,
        _row: &clax_store::bot_runs::Run,
        _pin: &PackPin,
    ) -> Result<(), HostError> {
        if self.withdrawn.load(Ordering::SeqCst) {
            return Err(HostError::new("forbidden", "the approval was withdrawn"));
        }
        Ok(())
    }
}

/// A thread run of the owner's on the artifact bound to the pack `t` at
/// `hash` with the operations `held`, and told of its skills those
/// operations are about.
fn pack_run(env: &Env, hash: &str, held: &[&str]) -> String {
    let held: Vec<String> = held.iter().map(ToString::to_string).collect();
    let pin = PackPin {
        artifact: env.aid.clone(),
        name: "t".into(),
        hash: hash.into(),
        version: 1,
        data: 0,
    };
    let pack = clax_bot::library::pack_of("t", &files("Call a.")).unwrap();
    let bindings = clax_bot::joins::bindings_of(
        &env.aid,
        "",
        Vec::new(),
        vec![clax_bot::library::pack_binding(&pin, held.clone())],
        &[],
        skills_told(&pack, hash, &held),
    )
    .unwrap();
    env.store
        .create_run_exclusive_bound(
            &clax_bot::run::bot_ctx(OWNER),
            NewRun {
                artifact_id: env.aid.clone(),
                person: OWNER.into(),
                request: RequestKind::Thread,
                thread_ids: vec![env.t1.clone()],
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

/// The tests' deps, with the skills provider over `source`.
fn deps(env: &Env, source: &Arc<Source>) -> clax_bot::Deps {
    let mut deps = env.deps();
    deps.providers.register(
        SKILLS_SURFACE,
        Arc::new(SkillsProvider::new(source.clone())),
    );
    deps
}

fn one_script(env: &Env, code: &str) {
    env.api.push(env.script_turn("tu_1", "Script", code));
    env.api.push(finish_turn("done"));
}

async fn finish(env: &Env, deps: &clax_bot::Deps, run: &str) -> RunStatus {
    let outcomes = env.drive(deps, run, &DriverId::mint()).await;
    match outcomes.last().unwrap().next {
        Next::Done(status) => status,
        other => panic!("the run did not end: {other:?}"),
    }
}

/// The value of run `run`'s one committed script step.
fn value(env: &Env, run: &str) -> Value {
    let steps: Vec<Step> = env.store.run_with_steps(run).unwrap().unwrap().1;
    let scripts: Vec<&Step> = steps
        .iter()
        .filter(|s| s.kind == StepKind::Script)
        .collect();
    assert_eq!(scripts.len(), 1, "{steps:?}");
    scripts[0].payload.as_ref().unwrap()["outcome"]["value"].clone()
}

fn journal(env: &Env, run: &str) -> Vec<(String, bool)> {
    env.store
        .bot_calls(run, 2)
        .unwrap()
        .iter()
        .map(|c| (c.op().to_string(), c.ok()))
        .collect()
}

const READS: &str = r#"
const code = async (name) => { try { return await clax.skills.read(name); } catch (e) { return e.code; } };
return [await code("on-a"), await code("on-b"), await code("t/on-a")];
"#;

/// A listed name answers its text, its pack and its description; a name
/// the run was not told of (a skill about an operation it does not
/// hold, or a name qualified by its pack) is `not_found`; each read is
/// journaled.
#[tokio::test]
async fn a_listed_skill_is_read_and_one_not_listed_is_not_found() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("Call a."));
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(&env, READS);
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    assert_eq!(
        value(&env, &run),
        json!([
            {"name": "on-a", "pack": "t", "description": "How to a.", "text": "Call a."},
            "not_found",
            "not_found",
        ])
    );
    assert_eq!(
        journal(&env, &run),
        [
            ("skills.read".to_string(), true),
            ("skills.read".to_string(), false),
            ("skills.read".to_string(), false),
        ]
    );
}

/// The text read is the one kept under the hash the run is bound to,
/// whatever a later approval of the pack keeps.
#[tokio::test]
async fn the_text_read_is_the_pinned_hashs() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("As approved first."));
    source.keep(H2, files("As approved later."));
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(&env, r#"return (await clax.skills.read("on-a")).text;"#);
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("As approved first."));
}

/// A step run again after a crash, its read journaled, is answered the
/// text the journal holds, not the one kept now.
#[tokio::test]
async fn a_read_made_again_is_answered_from_the_journal() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("Before the crash."));
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(&env, r#"return (await clax.skills.read("on-a")).text;"#);
    let mut crashing = deps(&env, &source);
    let fired = Arc::new(AtomicBool::new(false));
    crashing.crash = Some(Arc::new(move |p| {
        p == CrashPoint::BeforeCommit {
            step: 2,
            kind: StepKind::Script,
        } && !fired.swap(true, Ordering::SeqCst)
    }));
    let outcomes = env.drive(&crashing, &run, &DriverId::mint()).await;
    assert_eq!(
        outcomes.last().unwrap().next,
        Next::Waiting(Wait::Crashed),
        "{outcomes:?}"
    );
    // The dead driver's claim lapses, and the kept text changes.
    env.clock.advance(61);
    source.keep(H1, files("After the crash."));
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("Before the crash."));
}

/// A read after the pack's approval was withdrawn is `forbidden`,
/// journaled as the call's outcome.
#[tokio::test]
async fn a_read_after_a_withdrawal_is_forbidden() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("Call a."));
    source.withdrawn.store(true, Ordering::SeqCst);
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(
        &env,
        r#"try { await clax.skills.read("on-a"); return "read"; } catch (e) { return e.code; }"#,
    );
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("forbidden"));
    assert_eq!(journal(&env, &run), [("skills.read".to_string(), false)]);
}

/// A read counts against the script's calls like any other.
#[tokio::test]
async fn a_read_counts_against_the_scripts_calls() {
    let env = Env::new().await;
    env.set(|s| s.script_max_calls = 1);
    let source = Arc::new(Source::default());
    source.keep(H1, files("Call a."));
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(
        &env,
        r#"await clax.skills.read("on-a"); await clax.skills.read("on-a"); return "past the limit";"#,
    );
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    let steps: Vec<Step> = env.store.run_with_steps(&run).unwrap().unwrap().1;
    let payload = steps
        .iter()
        .find(|s| s.kind == StepKind::Script)
        .and_then(|s| s.payload.clone())
        .unwrap();
    assert_eq!(payload["outcome"]["value"], Value::Null, "{payload}");
    assert!(payload["outcome"]["error"].is_object(), "{payload}");
    assert_eq!(journal(&env, &run), [("skills.read".to_string(), true)]);
}

/// A run told of no skill (it holds no operation one is about) has no
/// binding of `skills`, and its script no `clax.skills`.
#[tokio::test]
async fn a_run_told_of_no_skill_has_no_clax_skills() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("Call a."));
    // `on-b` is about `t.b`; a binding holding only an operation of
    // neither skill is made by naming none.
    let run = pack_run(&env, H1, &[]);
    let (_, made) = env.run_as_made(&run);
    assert!(made.bindings().unwrap().of(SKILLS_SURFACE).is_none());
    one_script(&env, "return typeof clax.skills;");
    let deps = deps(&env, &source);
    assert_eq!(finish(&env, &deps, &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("undefined"));
}
