//! A pack's skills through a run (`clax_bot::skills`): a run told of a
//! skill reads its text with `clax.skills.read`, from the files recorded
//! under the hash its listing names, as a journaled call answered from
//! the journal when its step runs again; a skill is named
//! `<pack>/<skill>`, and a name it was not told of, a bare one among them,
//! is `not_found`; a read the gate refuses is `forbidden`; and every run of
//! Clax's own kind, told of a pack's skill or not, reads Clax's own
//! guides (`clax/packs`, `clax_bot::skills::builtin`).

use crate::common::*;
use clax_bot::library::PackPin;
use clax_bot::run::CrashPoint;
use clax_bot::skills::{SKILLS_SURFACE, SkillSource, SkillsProvider, skills_told};
use clax_bot::{Next, Wait};
use clax_bot_sandbox::HostError;
use clax_pack::ValidPack;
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

/// What the tests' runs read skills from: recorded files by hash, and
/// whether the gate refuses.
#[derive(Default)]
struct Source {
    kept: Mutex<BTreeMap<String, BTreeMap<String, String>>>,
    refused: AtomicBool,
}

impl Source {
    fn keep(&self, hash: &str, files: BTreeMap<String, String>) {
        self.kept.lock().unwrap().insert(hash.to_string(), files);
    }
}

#[async_trait::async_trait]
impl SkillSource for Source {
    async fn pack(&self, pin: &PackPin) -> Result<Result<ValidPack, String>, HostError> {
        let kept = self.kept.lock().unwrap().get(&pin.hash).cloned();
        Ok(kept
            .ok_or_else(|| "its files are no longer kept".to_string())
            .and_then(|f| clax_bot::library::pack_of(&pin.name, &f)))
    }

    async fn check(
        &self,
        _row: &clax_store::bot_runs::Run,
        _pin: &PackPin,
    ) -> Result<(), HostError> {
        if self.refused.load(Ordering::SeqCst) {
            return Err(HostError::new("forbidden", "the gate refuses"));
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
const code = async (name) => { try { return await clax.skills.read(name); } catch (e) { return [e.code, e.message]; } };
return [await code("t/on-a"), await code("t/on-b"), await code("on-a")];
"#;

/// A listed name, `<pack>/<skill>`, answers its text, its pack and its
/// description; a name the run was not told of (a skill about an
/// operation it does not hold) is `not_found`, and so is a bare name,
/// its message naming the qualified one; each read is journaled.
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
            {"name": "t/on-a", "pack": "t", "description": "How to a.", "text": "Call a.", "hash": H1},
            ["not_found", "this run was told of no skill t/on-b"],
            ["not_found", "a skill is named <pack>/<skill>: read t/on-a"],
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

/// The text read is the one recorded under the hash the run is bound
/// to, whatever a later version of the pack records.
#[tokio::test]
async fn the_text_read_is_the_pinned_hashs() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("As approved first."));
    source.keep(H2, files("As approved later."));
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(&env, r#"return (await clax.skills.read("t/on-a")).text;"#);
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
    one_script(&env, r#"return (await clax.skills.read("t/on-a")).text;"#);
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

/// A read the gate refuses is `forbidden`, journaled as the call's
/// outcome.
#[tokio::test]
async fn a_read_the_gate_refuses_is_forbidden() {
    let env = Env::new().await;
    let source = Arc::new(Source::default());
    source.keep(H1, files("Call a."));
    source.refused.store(true, Ordering::SeqCst);
    let run = pack_run(&env, H1, &["t.a"]);
    one_script(
        &env,
        r#"try { await clax.skills.read("t/on-a"); return "read"; } catch (e) { return e.code; }"#,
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
        r#"await clax.skills.read("t/on-a"); await clax.skills.read("t/on-a"); return "past the limit";"#,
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

/// A run told of no pack's skill (it holds no operation one is about)
/// keeps no binding of `skills`, and is bound to it all the same for
/// Clax's own guides, which the default provider serves with no pack
/// and no gate: `clax/packs` answers its text and the hash of it, a
/// pack's skill it was not told of is `not_found`, and a bare guide's
/// name is `not_found` naming the qualified one.
#[tokio::test]
async fn a_run_told_of_no_skill_reads_claxs_own_guides() {
    let env = Env::new().await;
    let run = pack_run(&env, H1, &[]);
    let (_, made) = env.run_as_made(&run);
    assert!(made.bindings().unwrap().of(SKILLS_SURFACE).is_none());
    one_script(
        &env,
        r#"
const code = async (name) => { try { return await clax.skills.read(name); } catch (e) { return [e.code, e.message]; } };
const guide = await code("clax/packs");
return [guide.name, guide.pack, guide.hash, guide.text.slice(0, 7), await code("t/on-a"), await code("packs"), await code("nothing")];
"#,
    );
    assert_eq!(finish(&env, &env.deps(), &run).await, RunStatus::Finished);
    let packs = clax_bot::skills::builtin::guide("clax/packs").unwrap();
    assert!(packs.text.starts_with("# Packs"));
    assert_eq!(
        value(&env, &run),
        json!([
            "clax/packs",
            "clax",
            clax_bot::skills::builtin::hash(packs),
            "# Packs",
            ["not_found", "this run was told of no skill t/on-a"],
            [
                "not_found",
                "a skill is named <pack>/<skill>: read clax/packs"
            ],
            ["not_found", "this run was told of no skill nothing"],
        ])
    );
}

/// A run of Clax's own kind with no pack, made as every such run was
/// before packs (its bindings of version 1), reads Clax's own guides.
#[tokio::test]
async fn a_plain_thread_run_reads_claxs_own_guides() {
    let env = Env::new().await;
    let run = env.run();
    one_script(
        &env,
        r#"return (await clax.skills.read("clax/sample")).pack;"#,
    );
    assert_eq!(finish(&env, &env.deps(), &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("clax"));
}

/// The packs' check a person's own Clax installs, as far as a run can
/// tell it apart: the Pack API's static checks against Clax's own
/// names, then every case through the library runtime, a version
/// refused `invalid_pack` or `tests_failed` as the daemon's check
/// refuses it (`clax_server::packs::PackCheck`, which this crate cannot
/// reach).
struct PackCheck;

#[async_trait::async_trait]
impl clax_core::packs::VersionCheck for PackCheck {
    async fn check(
        &self,
        tree: &clax_core::packs::VersionTree<'_>,
    ) -> clax_core::Result<(
        Vec<clax_core::packs::VersionPack>,
        Vec<clax_core::packs::PackForRuns>,
    )> {
        use clax_core::packs::{CODE_INVALID_PACK, CODE_TESTS_FAILED, PackRefused};
        let mut files = BTreeMap::new();
        for path in tree.files.keys() {
            if (path == "clax.json" || path.starts_with("packs/"))
                && let Some(bytes) = tree.read(path).await?
            {
                files.insert(path.clone(), bytes);
            }
        }
        let reserved = clax_surface::Reserved::of(&[clax_bot::api::definition()]);
        let report = clax_pack::check(&files, &clax_pack::Settings::default(), &reserved);
        let refused = |code: &'static str, message: String| -> clax_core::CoreError {
            PackRefused {
                code,
                message,
                detail: serde_json::Map::new(),
            }
            .into()
        };
        if !report.ok() {
            return Err(refused(CODE_INVALID_PACK, format!("{:?}", report.refusals)));
        }
        let sandbox = clax_bot_js::QuickJs::new(Vec::<String>::new());
        for pack in &report.valid {
            for (name, verdict, _) in
                clax_pack_run::run_cases(&sandbox, pack, &report.valid, &[]).await
            {
                if verdict.status != clax_pack::Status::Passed {
                    return Err(refused(CODE_TESTS_FAILED, format!("{name}: {verdict:?}")));
                }
            }
        }
        let packs = report
            .valid
            .iter()
            .map(|p| clax_core::packs::VersionPack {
                name: p.name.clone(),
                hash: p.hash.to_string(),
                clax_pack: p.manifest.version.to_string(),
                data: p.manifest.data,
            })
            .collect();
        // What a run needs of each: its library's operations and its
        // files but `cases/` (the guide's pack depends on none).
        let for_runs = report
            .valid
            .iter()
            .map(|p| {
                let dir = format!("packs/{}/", p.name);
                clax_core::packs::PackForRuns {
                    name: p.name.clone(),
                    deps: BTreeMap::new(),
                    operations: p
                        .answerers
                        .library
                        .iter()
                        .map(|op| format!("{}.{op}", p.name))
                        .collect(),
                    texts: files
                        .iter()
                        .filter_map(|(path, bytes)| {
                            let rel = path.strip_prefix(&dir)?;
                            (!rel.starts_with("cases/"))
                                .then(|| (rel.to_string(), String::from_utf8_lossy(bytes).into()))
                        })
                        .collect(),
                }
            })
            .collect();
        Ok((packs, for_runs))
    }
}

/// The path from a request for a clax's own operations to a published
/// clax with a pack is open to a model: a scripted model reads `clax/packs`, writes the
/// guide's example into the draft (the page left as it was), and
/// `draft.publish` passes the packs' checks and cases and publishes the
/// version. It cannot show that a real model follows the guide; it shows
/// that following it works.
#[tokio::test]
async fn a_run_that_follows_the_packs_guide_publishes_a_clax_with_a_pack() {
    let env = Env::new().await;
    env.store.set_version_check(Arc::new(PackCheck));
    let run = env.run();
    let guide = clax_bot::skills::builtin::guide("clax/packs").unwrap();
    let files = clax_bot::skills::builtin::example(guide.text);
    assert!(files.contains_key("packs/bar/lib.js"), "{files:?}");
    let code = [
        "const guide = await clax.skills.read(\"clax/packs\");",
        "if (!guide.text.includes(\"#### `packs/bar/lib.js`\")) throw new Error(\"no example\");",
        &format!("const files = {};", serde_json::to_string(&files).unwrap()),
        "for (const [path, text] of Object.entries(files)) await clax.files.write(path, text);",
        "const published = await clax.draft.publish({ note: \"The bar's menu, as a pack\" });",
        "return { hash: guide.hash, version: published.version };",
    ]
    .join("\n");
    env.api.push(script_turn("tu_1", "Mo", &code));
    env.api.push(finish_turn("done"));
    assert_eq!(finish(&env, &env.deps(), &run).await, RunStatus::Finished);
    let v = value(&env, &run);
    assert_eq!(
        v["hash"],
        json!(clax_bot::skills::builtin::hash(guide)),
        "{v}"
    );
    assert_eq!(v["version"], json!(2), "{v}");
    let ops = journal(&env, &run);
    assert_eq!(ops.first(), Some(&("skills.read".to_string(), true)));
    assert_eq!(
        ops.last(),
        Some(&("draft.publish".to_string(), true)),
        "{ops:?}"
    );
}

/// The binding of `skills` a run of Clax's own kind is given at each
/// bind, not stored with it, is the same at every tick, and its system
/// prompt is the one its first turn was sent, kept with the run: a run
/// whose driver died after its first turn and was resumed by another is
/// sent the same system prompt, and its script still reads a guide.
#[tokio::test]
async fn a_resumed_run_has_the_same_guides_binding_and_prompt() {
    let env = Env::new().await;
    let run = env.run();
    one_script(&env, r#"return (await clax.skills.read("clax/db")).name;"#);
    let mut crashing = env.deps();
    let fired = Arc::new(AtomicBool::new(false));
    crashing.crash = Some(Arc::new(move |p| {
        p == CrashPoint::BeforeCommit {
            step: 2,
            kind: StepKind::Script,
        } && !fired.swap(true, Ordering::SeqCst)
    }));
    let (row, made) = env.run_as_made(&run);
    let first = env.deps().providers.bind(&row, &made).unwrap();
    let outcomes = env.drive(&crashing, &run, &DriverId::mint()).await;
    assert_eq!(
        outcomes.last().unwrap().next,
        Next::Waiting(Wait::Crashed),
        "{outcomes:?}"
    );
    env.clock.advance(61);
    // The script step is run again: the model is asked nothing more
    // until the finish.
    assert_eq!(finish(&env, &env.deps(), &run).await, RunStatus::Finished);
    assert_eq!(value(&env, &run), json!("clax/db"));
    let (row, made) = env.run_as_made(&run);
    let again = env.deps().providers.bind(&row, &made).unwrap();
    assert_eq!(first.info.bindings, again.info.bindings);
    assert!(made.bindings().unwrap().of(SKILLS_SURFACE).is_none());
    let systems: Vec<Value> = env
        .api
        .requests()
        .iter()
        .map(|r| r.body["system"].clone())
        .collect();
    assert!(systems.len() >= 2, "{}", systems.len());
    assert!(systems.iter().all(|s| *s == systems[0]));
}
