//! A pack's library as a run's surface (`clax_bot::library`): the
//! provider conformance suite played on `LibraryProvider` over a fake
//! `LibraryEnv` (a scratch store as the run's person, whose reads a case
//! can make fail once); a call the journal
//! holds runs no library and charges nothing; and a run cancelled during
//! a library call writes nothing and is made again.

use crate::common::*;
use async_trait::async_trait;
use clax_bot::library::{
    LibraryCallCx, LibraryEnv, LibraryProvider, PackPin, PackTree, pack_binding,
};
use clax_bot::provider_conformance::{Maybe, OpCall, ProviderFixture, check_provider};
use clax_bot::surface::{Binding, End, RunInfo, SurfaceLimits, SurfaceProvider};
use clax_bot_sandbox::{HostError, Sandbox};
use clax_core::ArtifactId;
use clax_core::audit::AuditCtx;
use clax_core::packs::{VersionCheck, VersionPack, VersionTree};
use clax_core::publish::{PublishRequest, validate};
use clax_pack_run::{Gate, InnerWrite, LibraryDocs, ScratchDocs};
use clax_store::bot_runs::Run;
use clax_store::docs::{BatchWrite, Doc, DocPage, Filter, Written};
use clax_store::landed::WriteFailed;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const SURFACE: &str = "/** A pack for the provider cases. */\ndeclare const t: {\n  /** How many cards. @read */\n  count(): Promise<Int>;\n  /** Adds a card whose ID the call's seed draws. @write */\n  add(prefix: string): Promise<unknown>;\n  /** Refuses. @write @throws nope */\n  refuse(id: string): Promise<unknown>;\n  /** Not given to runs. @read */\n  hidden(): Promise<Int>;\n};\n";
const LIB: &str = "export async function count() {\n  return (await clax.db.query(\"cards\", {})).length;\n}\nexport async function add(prefix) {\n  const id = prefix + \"-\" + Math.floor(Math.random() * 1e9);\n  return clax.db.batch([{ op: \"set\", collection: \"cards\", id, data: {} }]);\n}\nexport async function refuse(id) {\n  throw clax.error(\"nope\", \"the pack refuses \" + id);\n}\nexport async function hidden() {\n  return 1;\n}\n";
const MANIFEST: &str =
    r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": ["cards"]}}}"#;

/// The pack's files by path from its directory.
fn texts() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("pack.json".to_string(), MANIFEST.to_string()),
        ("surface.d.ts".to_string(), SURFACE.to_string()),
        ("lib.js".to_string(), LIB.to_string()),
    ])
}

/// A version check that answers the pack `t` at `hash`.
struct Carries(String);

#[async_trait]
impl VersionCheck for Carries {
    async fn check(&self, _tree: &VersionTree<'_>) -> clax_core::Result<Vec<VersionPack>> {
        Ok(vec![VersionPack {
            name: "t".into(),
            hash: self.0.clone(),
            clax_pack: "1.0".into(),
            data: 0,
        }])
    }

    async fn for_runs(
        &self,
        _tree: &VersionTree<'_>,
        _packs: &[VersionPack],
    ) -> clax_core::Result<Vec<clax_core::packs::PackForRuns>> {
        Ok(vec![clax_core::packs::PackForRuns {
            name: "t".into(),
            deps: BTreeMap::new(),
            operations: vec!["t.count".into(), "t.add".into(), "t.refuse".into()],
            texts: texts(),
        }])
    }
}

/// The documents of every library call: one scratch store, shared, whose
/// next read fails, not answered, when the flag is up.
struct Shared(Arc<ScratchDocs>, Arc<AtomicBool>);

impl Shared {
    fn reached(&self) -> clax_core::Result<()> {
        if self.1.swap(false, Ordering::SeqCst) {
            return Err(clax_core::CoreError::InvalidContext(
                "the documents could not be reached".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl LibraryDocs for Shared {
    fn rules(&self) -> &clax_core::db::Rules {
        self.0.rules()
    }
    async fn collections(&self) -> clax_core::Result<Vec<String>> {
        self.0.collections().await
    }
    async fn list(
        &self,
        c: &str,
        l: Option<usize>,
        cur: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.reached()?;
        self.0.list(c, l, cur).await
    }
    async fn get(&self, c: &str, id: &str) -> clax_core::Result<Option<Doc>> {
        self.reached()?;
        self.0.get(c, id).await
    }
    async fn query(
        &self,
        c: &str,
        f: Vec<Filter>,
        cur: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.reached()?;
        self.0.query(c, f, cur).await
    }
    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> Result<Vec<Written>, WriteFailed> {
        self.0.batch(call, writes, gate).await
    }
}

/// A run's library environment over one scratch store: it counts the
/// library calls it was asked documents for (one for each library that
/// ran), and lets a test cancel the run during the next one.
struct FakeEnv {
    docs: Arc<ScratchDocs>,
    fail_read: Arc<AtomicBool>,
    ran: AtomicU64,
    cancel_next: std::sync::Mutex<Option<clax_bot_sandbox::CancelToken>>,
}

#[async_trait]
impl LibraryEnv for FakeEnv {
    async fn docs<'a>(&'a self, _cx: LibraryCallCx<'a>) -> Box<dyn LibraryDocs + 'a> {
        self.ran.fetch_add(1, Ordering::SeqCst);
        if let Some(token) = self.cancel_next.lock().unwrap().take() {
            token.cancel();
        }
        Box::new(Shared(self.docs.clone(), self.fail_read.clone()))
    }
    async fn reach(&self, _row: &Run) -> Result<(), HostError> {
        Ok(())
    }
    async fn began(
        &self,
        _row: &Run,
        _fixture: Option<&str>,
        first: &str,
    ) -> Result<bool, HostError> {
        self.docs
            .began(first)
            .map_err(|e| HostError::new("unavailable", e.to_string()).retryable())
    }
}

/// The pack `t` carried by a new version of the environment's artifact
/// for thread runs: its pin.
fn published(env: &Env) -> (PackPin, PackTree) {
    let pack = clax_bot::library::pack_of("t", &texts()).unwrap();
    let hash = pack.hash.to_string();
    env.store.set_version_check(Arc::new(Carries(hash.clone())));
    let id = ArtifactId::parse(&env.aid).unwrap();
    let mut files: serde_json::Map<String, Value> = texts()
        .into_iter()
        .map(|(p, t)| {
            (
                format!("packs/t/{p}"),
                json!({"content": t, "encoding": "utf8"}),
            )
        })
        .collect();
    files.insert(
        "clax.json".into(),
        json!({"content": r#"{"capabilities": {"db": {}}, "bot": {"packs": ["t"]}}"#, "encoding": "utf8"}),
    );
    files.insert(
        "index.html".into(),
        json!({"content": "<p>t", "encoding": "utf8"}),
    );
    let req: PublishRequest =
        serde_json::from_value(json!({"title": "T", "files": files, "if_version": env.store.get_artifact(&id).unwrap().unwrap().current_version})).unwrap();
    let published = env
        .store
        .publish_version(&AuditCtx::DAEMON, &id, validate(req).unwrap(), None)
        .unwrap();
    let version = published.0.current_version;
    let pin = PackPin {
        artifact: env.aid.clone(),
        name: "t".into(),
        hash,
        version,
        data: 0,
    };
    let tree = PackTree {
        packs: vec![pack],
        pins: BTreeMap::from([("t".to_string(), pin.clone())]),
    };
    (pin, tree)
}

fn run_info(id: &str, pin: &PackPin) -> RunInfo {
    let stored = pack_binding(
        pin,
        vec!["t.count".into(), "t.add".into(), "t.refuse".into()],
    );
    RunInfo {
        id: id.to_string(),
        person: clax_store::roles::OWNER.to_string(),
        model: "claude-sonnet-5-5".to_string(),
        kind: "clax.thread".to_string(),
        request: json!({}),
        bindings: vec![Binding {
            surface: "t".into(),
            hash: stored.hash().map(str::to_string),
            scope: stored.scope().clone(),
            operations: stored.operations().unwrap_or_default().to_vec(),
            limits: SurfaceLimits::default(),
        }],
    }
}

struct Fixture {
    fixture: ProviderFixture,
    env: Arc<FakeEnv>,
}

fn fixture(env: &Env) -> Fixture {
    let (pin, tree) = published(env);
    let docs = Arc::new(ScratchDocs::new(&BTreeMap::new()).unwrap());
    let fail_read = Arc::new(AtomicBool::new(false));
    let fake = Arc::new(FakeEnv {
        docs: docs.clone(),
        fail_read: fail_read.clone(),
        ran: AtomicU64::new(0),
        cancel_next: std::sync::Mutex::new(None),
    });
    let run = env.run();
    let sandbox: Arc<dyn Sandbox> = Arc::new(clax_bot_js::QuickJs::new(Vec::<String>::new()));
    let provider = LibraryProvider::new(
        pin.clone(),
        Arc::new(tree),
        Some(vec!["t.count".into(), "t.add".into(), "t.refuse".into()]),
        env.store.clone(),
        fake.clone(),
        sandbox,
    )
    .unwrap();
    let state = {
        let docs = docs.clone();
        move || {
            let all = docs.documents().map_err(|e| e.to_string())?;
            Ok(json!(
                all.get("cards")
                    .map(|c| c.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default()
            ))
        }
    };
    let fixture = ProviderFixture {
        provider: Arc::new(provider) as Arc<dyn SurfaceProvider>,
        store: env.store.clone(),
        run: run_info(&run, &pin),
        read: OpCall::new("t.count", json!([])),
        disturb: Maybe::Lacks(
            "a library call performed again at its place answers from its inner calls' rows (section 8.9): a card written to the scratch store from outside after the first read is not seen by the read performed again, so the two answers cannot differ",
        ),
        write: OpCall::new("t.add", json!(["w"])),
        second_write: OpCall::new("t.add", json!(["v"])),
        state: Box::new(state),
        refused: OpCall::new("t.refuse", json!(["x"])),
        outside: OpCall::new("t.hidden", json!([])),
        cancelled_run: run_info(&env.run(), &pin),
        staged: Maybe::Lacks("a library's batch takes effect when it is made"),
        ending_run: run_info(&env.run(), &pin),
        end: End::Stopped {
            reason: "run_cap".into(),
            limit: Some("40 steps".into()),
            credits_reset: None,
        },
        result: None,
        noticed: Box::new(|| Ok(json!([]))),
        // `t.count` whose query the documents do not answer: the call
        // ends unavailable, before any write, and nothing is kept.
        unwritten: Maybe::Has(clax_bot::provider_conformance::Unwritten {
            call: OpCall::new("t.count", json!([])),
            arm: Box::new(move || fail_read.store(true, Ordering::SeqCst)),
        }),
        waiting: Maybe::Lacks("a library never waits (section 8.9)"),
        untagged: Maybe::Lacks("a library never answers that it waits"),
        fail_once: Maybe::Lacks(
            "a library provider's begin only reads the step's clock and its ending does nothing",
        ),
        lifecycle: Maybe::Lacks("a library provider keeps no record of the hooks it is told"),
    };
    Fixture { fixture, env: fake }
}

/// The cases a library provider is not played through, each for the
/// reason its fixture gives.
const NOT_APPLICABLE: &[&str] = &[
    "a_reads_answer_is_the_providers_and_its_replay_the_journals",
    "a_waiting_call_leaves_no_row_is_applied_once_and_is_answered_from_its_entry",
    "a_waiting_answer_from_an_operation_not_tagged_waits_is_the_providers_error",
    "a_begin_that_fails_leaves_the_step_to_be_begun_again",
    "a_cancelled_step_keeps_no_write_that_waited_for_its_commit",
    "an_ending_that_failed_is_made_again_in_the_next_attempt",
    "the_hooks_the_provider_was_told_are_what_the_run_loop_owes",
];

#[tokio::test]
async fn the_library_provider_passes_the_provider_conformance_suite() {
    let env = Env::new().await;
    let f = fixture(&env);
    let mut failed = Vec::new();
    for (name, result) in check_provider(&f.fixture, NOT_APPLICABLE).await {
        if let Err(e) = result {
            failed.push(format!("{name}: {e}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    assert!(f.env.ran.load(Ordering::SeqCst) > 0);
}

/// One run of the fixture's, claimed, at its first script step.
struct Stepped {
    run: RunInfo,
    driver: clax_store::bot_runs::DriverId,
    cancel: clax_bot_sandbox::CancelToken,
}

impl Stepped {
    fn new(env: &Env, f: &Fixture) -> Stepped {
        let run = f.fixture.run.clone();
        let driver = clax_store::bot_runs::DriverId::mint();
        env.store.claim_run(&run.id, &driver, 60).unwrap().unwrap();
        Stepped {
            run,
            driver,
            cancel: clax_bot_sandbox::CancelToken::new(),
        }
    }

    fn cx<'a>(&'a self, env: &'a Env) -> clax_bot::surface::StepCx<'a> {
        let step = env
            .store
            .begin_step(
                &self.run.id,
                &self.driver,
                1,
                clax_store::bot_runs::StepKind::Script,
            )
            .unwrap();
        clax_bot::surface::StepCx::new(
            &self.run,
            &self.run.bindings[0],
            1,
            step.attempt,
            &[],
            clax_bot::surface::Claim::new(&env.store, &self.driver, &self.run.id),
            &self.cancel,
        )
    }
}

/// The run's rows on pack `t`'s library compute line; none is on script
/// compute, which only a model's script is charged on.
fn compute_lines(env: &Env, run: &str) -> usize {
    let rows = env.store.usage_of_run(run).unwrap();
    assert!(
        rows.iter()
            .all(|r| r.line != clax_store::credits::LINE_SCRIPT_COMPUTE),
        "{rows:?}"
    );
    rows.iter()
        .filter(|r| r.line == clax_store::credits::library_line("t"))
        .count()
}

/// A call made again with the journal's entry for its place is answered
/// from the entry: the library does not run, and nothing is charged.
#[tokio::test]
async fn a_replayed_call_runs_no_library_and_charges_nothing() {
    use clax_bot::surface::{Bound, Journal, dispatch};
    let env = Env::new().await;
    let f = fixture(&env);
    let s = Stepped::new(&env, &f);
    let cx = s.cx(&env);
    let session = f.fixture.provider.begin(cx).await.unwrap();
    let bound = [Bound {
        binding: cx.binding,
        provider: &*f.fixture.provider,
        session: &*session,
    }];
    let place = cx.place(0).unwrap();
    let raw = json!(["w"]);
    let first = dispatch(&bound, &cx.claim, &place, "t.add", &raw, None).await;
    assert_eq!(first.journal(), Journal::Written);
    assert!(first.result().is_ok(), "{:?}", first.result());
    assert_eq!(f.env.ran.load(Ordering::SeqCst), 1);
    let charged = compute_lines(&env, &s.run.id);
    assert_eq!(charged, 1, "the library call's compute");
    let entry = env
        .store
        .bot_calls(&s.run.id, 1)
        .unwrap()
        .into_iter()
        .find(|e| e.seq() == place.seq)
        .unwrap();
    let cards = f.env.docs.documents().unwrap();
    let again = dispatch(&bound, &cx.claim, &place, "t.add", &raw, Some(&entry)).await;
    assert_eq!(again.result(), first.result());
    assert_eq!(
        f.env.ran.load(Ordering::SeqCst),
        1,
        "the library did not run"
    );
    assert_eq!(again.note().cost_milli().unwrap_or(0), 0);
    assert_eq!(compute_lines(&env, &s.run.id), charged, "nothing charged");
    assert_eq!(f.env.docs.documents().unwrap(), cards, "nothing written");
}

/// A library call whose batch landed and whose row was not kept, made
/// again at its place with other arguments (the step run again took
/// another path): the store holds the first batch under the place's
/// operation ID, so the call is answered `replay_diverged`, which ends
/// the replay ([`clax_bot::surface::Answer::diverged`]). No row is kept at
/// the call's place or its batch's (never a `key_reused` refusal beside a
/// batch that landed), and nothing is written again.
#[tokio::test]
async fn a_library_batch_made_again_with_other_arguments_ends_the_replay() {
    use clax_bot::surface::{Bound, Journal, dispatch};
    let env = Env::new().await;
    let f = fixture(&env);
    let s = Stepped::new(&env, &f);
    let cx = s.cx(&env);
    let session = f.fixture.provider.begin(cx).await.unwrap();
    let bound = [Bound {
        binding: cx.binding,
        provider: &*f.fixture.provider,
        session: &*session,
    }];
    let place = cx.place(0).unwrap();
    let fired = Arc::new(AtomicBool::new(false));
    let once = fired.clone();
    env.store.set_record_fault(Some(Arc::new(move |e| {
        e.op() == "db.batch" && !once.swap(true, Ordering::SeqCst)
    })));
    let first = dispatch(&bound, &cx.claim, &place, "t.add", &json!(["w"]), None).await;
    assert!(fired.load(Ordering::SeqCst));
    assert_eq!(first.journal(), Journal::Abandoned, "{:?}", first.result());
    env.store.set_record_fault(None);
    let landed = f.env.docs.documents().unwrap();
    assert_eq!(landed["cards"].len(), 1, "the batch landed");
    // The step run again: a new attempt, the call at the same place with
    // other arguments.
    let again = Stepped {
        run: s.run.clone(),
        driver: s.driver.clone(),
        cancel: clax_bot_sandbox::CancelToken::new(),
    };
    let cx = again.cx(&env);
    let session = f.fixture.provider.begin(cx).await.unwrap();
    let bound = [Bound {
        binding: cx.binding,
        provider: &*f.fixture.provider,
        session: &*session,
    }];
    let other = dispatch(
        &bound,
        &cx.claim,
        &cx.place(0).unwrap(),
        "t.add",
        &json!(["v"]),
        None,
    )
    .await;
    assert_eq!(other.journal(), Journal::Diverged, "{:?}", other.result());
    assert_eq!(
        other.result().as_ref().err().map(|e| e.code.as_str()),
        Some("replay_diverged"),
        "{:?}",
        other.result()
    );
    assert_eq!(
        env.store.bot_calls(&s.run.id, 1).unwrap().len(),
        0,
        "no row kept"
    );
    assert_eq!(f.env.docs.documents().unwrap(), landed, "nothing written");
}

/// A run cancelled while a library call runs: the call answers that
/// nothing was written, leaves no row at its place, writes nothing, and
/// the call made again (the step run again) writes once.
#[tokio::test]
async fn a_run_cancelled_during_a_library_call_writes_nothing_and_is_made_again() {
    use clax_bot::surface::{Bound, Journal, dispatch};
    let env = Env::new().await;
    let f = fixture(&env);
    let s = Stepped::new(&env, &f);
    let cx = s.cx(&env);
    let session = f.fixture.provider.begin(cx).await.unwrap();
    let bound = [Bound {
        binding: cx.binding,
        provider: &*f.fixture.provider,
        session: &*session,
    }];
    let place = cx.place(0).unwrap();
    let raw = json!(["w"]);
    *f.env.cancel_next.lock().unwrap() = Some(s.cancel.clone());
    let stopped = dispatch(&bound, &cx.claim, &place, "t.add", &raw, None).await;
    assert_eq!(
        stopped.journal(),
        Journal::Unwritten,
        "{:?}",
        stopped.result()
    );
    assert!(
        env.store
            .bot_calls(&s.run.id, 1)
            .unwrap()
            .iter()
            .all(|e| e.seq() != place.seq),
        "no row at the call's place"
    );
    assert!(
        !f.env.docs.documents().unwrap().contains_key("cards"),
        "nothing written"
    );
    // The step run again: a new attempt, a token not cancelled.
    let again = Stepped {
        run: s.run.clone(),
        driver: s.driver.clone(),
        cancel: clax_bot_sandbox::CancelToken::new(),
    };
    let cx = again.cx(&env);
    let session = f.fixture.provider.begin(cx).await.unwrap();
    let bound = [Bound {
        binding: cx.binding,
        provider: &*f.fixture.provider,
        session: &*session,
    }];
    let made = dispatch(
        &bound,
        &cx.claim,
        &cx.place(0).unwrap(),
        "t.add",
        &raw,
        None,
    )
    .await;
    assert_eq!(made.journal(), Journal::Written, "{:?}", made.result());
    assert_eq!(
        f.env.docs.documents().unwrap()["cards"].len(),
        1,
        "written once"
    );
}

/// A sandbox over the tests' own that keeps, for each script it is given,
/// its title, whether it may start a library service (1) and the CPU
/// limit it was given, and for each library call its service is invoked
/// with, `<pack>/lib.js`, 0 and its CPU limit, reporting it as having
/// used `library_cpu_us`; and counts the services made. Everything runs
/// under a CPU limit no test meets, so what a test reads is these figures
/// alone, whatever the machine's load.
struct Metered {
    inner: Arc<dyn Sandbox>,
    library_cpu_us: u64,
    seen: Arc<std::sync::Mutex<Vec<(String, u8, u64)>>>,
    services: Arc<std::sync::atomic::AtomicU32>,
    scripts: Arc<std::sync::Mutex<Vec<Reserved>>>,
}

/// What a [`Metered`] sandbox keeps of a script: whether it may publish,
/// whether its `clax` has `draft.publish`, and the person it runs for.
type Reserved = (bool, bool, Option<String>);

impl Metered {
    fn new(inner: Arc<dyn Sandbox>, library_cpu_us: u64) -> Metered {
        Metered {
            inner,
            library_cpu_us,
            seen: Arc::default(),
            services: Arc::default(),
            scripts: Arc::default(),
        }
    }
}

#[async_trait]
impl Sandbox for Metered {
    async fn run(
        &self,
        script: &clax_bot_sandbox::Script,
        host: &dyn clax_bot_sandbox::Host,
        limits: &clax_bot_sandbox::Limits,
        cancel: &clax_bot_sandbox::CancelToken,
    ) -> clax_bot_sandbox::ScriptOutcome {
        self.seen.lock().unwrap().push((
            script.title.clone(),
            u8::from(script.serves),
            limits.cpu_ms,
        ));
        self.scripts.lock().unwrap().push((
            script.publishes,
            script
                .ops
                .as_ref()
                .is_some_and(|ops| ops.iter().any(|op| op == "draft.publish")),
            script.person.clone(),
        ));
        let roomy = clax_bot_sandbox::Limits {
            cpu_ms: 60_000,
            ..*limits
        };
        self.inner.run(script, host, &roomy, cancel).await
    }

    fn serve(&self, spec: clax_bot_sandbox::ServiceSpec) -> Box<dyn clax_bot_sandbox::Service> {
        self.services
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let roomy = clax_bot_sandbox::ServiceSpec {
            limits: clax_bot_sandbox::Limits {
                cpu_ms: 60_000,
                ..spec.limits
            },
            ..spec
        };
        Box::new(MeteredService {
            inner: self.inner.serve(roomy),
            library_cpu_us: self.library_cpu_us,
            seen: self.seen.clone(),
        })
    }
}

/// A [`Metered`] sandbox's service.
struct MeteredService {
    inner: Box<dyn clax_bot_sandbox::Service>,
    library_cpu_us: u64,
    seen: Arc<std::sync::Mutex<Vec<(String, u8, u64)>>>,
}

#[async_trait]
impl clax_bot_sandbox::Service for MeteredService {
    async fn invoke(
        &self,
        call: &clax_bot_sandbox::Invocation,
        host: &dyn clax_bot_sandbox::Host,
        limits: &clax_bot_sandbox::Limits,
        cancel: &clax_bot_sandbox::CancelToken,
    ) -> clax_bot_sandbox::ScriptOutcome {
        self.seen
            .lock()
            .unwrap()
            .push((format!("{}/lib.js", call.pack), 0, limits.cpu_ms));
        let roomy = clax_bot_sandbox::Limits {
            cpu_ms: 60_000,
            ..*limits
        };
        let mut out = self.inner.invoke(call, host, &roomy, cancel).await;
        out.cpu_us = self.library_cpu_us;
        out
    }

    fn starts(&self) -> u32 {
        self.inner.starts()
    }
}

/// A thread run bound to the pack `t` as `published` records it,
/// and deps whose sandbox is `sandbox` and whose resolver serves the
/// pack's library over one empty scratch store.
fn bound_run(env: &Env, sandbox: Arc<dyn Sandbox>) -> (String, clax_bot::Deps) {
    let (pin, _) = published(env);
    let bindings = clax_bot::joins::bindings_of(
        &env.aid,
        "",
        Vec::new(),
        vec![pack_binding(
            &pin,
            vec!["t.count".into(), "t.add".into(), "t.refuse".into()],
        )],
        &[],
        Vec::new(),
    )
    .unwrap();
    let run = env
        .store
        .create_run_exclusive_bound(
            &clax_bot::run::bot_ctx(clax_store::roles::OWNER),
            clax_store::bot_runs::NewRun {
                artifact_id: env.aid.clone(),
                person: clax_store::roles::OWNER.into(),
                request: clax_store::bot_runs::RequestKind::Thread,
                thread_ids: vec![env.t1.clone()],
                model: "claude-sonnet-5-5".into(),
                key_source: clax_store::credits::KeySource::Instance,
                base_version: pin.version,
                agent_grant: None,
                web: String::new(),
            },
            &bindings,
        )
        .unwrap()
        .unwrap()
        .id;
    let fake = Arc::new(FakeEnv {
        docs: Arc::new(ScratchDocs::new(&BTreeMap::new()).unwrap()),
        fail_read: Arc::new(AtomicBool::new(false)),
        ran: AtomicU64::new(0),
        cancel_next: std::sync::Mutex::new(None),
    });
    let mut deps = env.deps_with(sandbox.clone());
    deps.providers
        .set_resolver(Arc::new(clax_bot::library::LibraryResolver::new(
            env.store.clone(),
            fake,
            sandbox,
        )));
    (run, deps)
}

/// The value of run `run`'s committed script step, and its calls at the
/// script's own places: each op and whether it was answered.
fn script_step(env: &Env, run: &str) -> (Value, Vec<(String, bool)>) {
    let steps = env.store.run_with_steps(run).unwrap().unwrap().1;
    let step = steps
        .iter()
        .find(|s| s.kind == clax_store::bot_runs::StepKind::Script)
        .expect("a script step");
    let calls = env
        .store
        .bot_calls(run, step.n)
        .unwrap()
        .iter()
        .filter(|c| c.seq() < clax_bot::host::NOTICE_SEQ)
        .map(|c| (c.op().to_string(), c.ok()))
        .collect();
    (
        step.payload.as_ref().unwrap()["outcome"]["value"].clone(),
        calls,
    )
}

/// A step's library calls share the script's own CPU limit: each runs
/// under what the step has left of it, and one made with nothing left is
/// not run and answers `provider_error`, journaled and charged nothing.
#[tokio::test]
async fn a_step_s_library_calls_share_the_script_s_cpu_limit() {
    let env = Env::new().await;
    // 5 ms for the step's library calls, each of which uses 3 ms.
    env.set(|s| s.script_cpu_ms = 5);
    let sandbox = Arc::new(Metered::new(env.sandbox.clone(), 3_000));
    let (run, deps) = bound_run(&env, sandbox.clone());
    env.api.push(env.script_turn(
        "tu_1",
        "Script",
        "const out = [];\nfor (let i = 0; i < 3; i++) {\n  try { out.push(await clax.t.count()); } catch (e) { out.push(e.code); }\n}\nreturn out;",
    ));
    env.api.push(finish_turn("done"));
    env.drive(&deps, &run, &clax_store::bot_runs::DriverId::mint())
        .await;
    let (value, calls) = script_step(&env, &run);
    assert_eq!(value, json!([0, 0, "provider_error"]));
    assert_eq!(
        calls,
        [
            ("t.count".to_string(), true),
            ("t.count".to_string(), true),
            ("t.count".to_string(), false),
        ]
    );
    // The first call was given the whole 5 ms, the second the 2 ms left,
    // and the third ran no sandbox.
    let libraries: Vec<u64> = sandbox
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(title, _, _)| title == "t/lib.js")
        .map(|(_, _, cpu_ms)| *cpu_ms)
        .collect();
    assert_eq!(libraries, [5, 2]);
    let library_rows = env
        .store
        .usage_of_run(&run)
        .unwrap()
        .iter()
        .filter(|r| r.line == clax_store::credits::library_line("t"))
        .count();
    assert_eq!(library_rows, 2, "the third charged nothing");
}

/// The step's script is given room for its library service when it binds
/// a pack, and none when it binds none; every library call of one script
/// execution runs in the one service it starts.
#[tokio::test]
async fn a_step_script_reserves_its_one_library_service() {
    let env = Env::new().await;
    let sandbox = Arc::new(Metered::new(env.sandbox.clone(), 1));
    let (run, deps) = bound_run(&env, sandbox.clone());
    env.api.push(env.script_turn(
        "tu_1",
        "Script",
        "return [await clax.t.count(), await clax.t.count(), await clax.t.count()];",
    ));
    env.api.push(finish_turn("done"));
    env.drive(&deps, &run, &clax_store::bot_runs::DriverId::mint())
        .await;
    let nests: Vec<(String, u8)> = sandbox
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(title, nests, _)| (title.clone(), *nests))
        .collect();
    assert_eq!(
        nests,
        [
            ("Script".to_string(), 1),
            ("t/lib.js".to_string(), 0),
            ("t/lib.js".to_string(), 0),
            ("t/lib.js".to_string(), 0)
        ]
    );
    assert_eq!(
        sandbox.services.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one service for the script execution's three calls"
    );
    // A run bound to no pack.
    sandbox.seen.lock().unwrap().clear();
    let plain = env.run();
    env.api.push(env.script_turn("tu_2", "Plain", "return 1;"));
    env.api.push(finish_turn("done"));
    env.drive(&deps, &plain, &clax_store::bot_runs::DriverId::mint())
        .await;
    let seen = sandbox.seen.lock().unwrap().clone();
    assert_eq!((seen[0].0.as_str(), seen[0].1), ("Plain", 0), "{seen:?}");
}

/// A step's script is run for its run's person, and is given room for a
/// publish's case exactly when its `clax` has `draft.publish`, inside
/// which a version's pack suite runs.
#[tokio::test]
async fn a_step_script_is_its_runs_persons_and_reserves_a_case_when_it_may_publish() {
    let env = Env::new().await;
    let sandbox = Arc::new(Metered::new(env.sandbox.clone(), 1));
    let (_, deps) = bound_run(&env, sandbox.clone());
    let plain = env.run();
    env.api.push(env.script_turn("tu_1", "Plain", "return 1;"));
    env.api.push(finish_turn("done"));
    env.drive(&deps, &plain, &clax_store::bot_runs::DriverId::mint())
        .await;
    let scripts = sandbox.scripts.lock().unwrap().clone();
    assert_eq!(
        scripts,
        [(true, true, Some(clax_store::roles::OWNER.to_string()))],
        "(publishes, has draft.publish, person)"
    );
}
