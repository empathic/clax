//! The packs' tests in a version check, a local daemon's or the Worker's
//! (the Pack API reference, 9.2; the packs design, section 5, "Cases"): a
//! version is recorded only when every pack it carries passes its cases.
//!
//! - **Where.** [`crate::packs::PackCheck`] asks [`Tests::check`] after the
//!   packs pass their static checks, under the artifact's content lock and
//!   before anything of the version is written, on every way a version is
//!   made. A refused version writes nothing: the previous one stays
//!   current, page and pack together.
//! - **How.** A pack's cases run through [`clax_pack_run::run_cases`], each
//!   on a scratch store of its own, in the sandbox ClaxBot's scripts run in
//!   ([`crate::bot::sandbox`]), under that sandbox's default limits: never
//!   on the clax's documents. They run on the runtime that installed the
//!   check, on a thread of its blocking pool, never on an async worker; on
//!   the Worker, which has neither, in the check's own future, in its
//!   Worker Loader sandbox ([`SandboxTests::with_case_wall`]).
//! - **Kept.** Each pack's result is kept by its hash, its Pack API version
//!   and the build ([`clax_pack_run::build_key`], [`PackTests::build`]) in
//!   `pack_test_results` (`clax_store::pack_tests`). A `passed` hash runs
//!   nothing again, nor does a `failed` one, which is refused from its kept
//!   report; an `inconclusive` one runs again at the next version that
//!   carries it, unless the person who answers for the clax accepted it on
//!   this build (`PUT /api/artifacts/<id>/pack-tests/<hash>`), and then it
//!   passes. A pack the clax's current version (for a fork, its
//!   source's) carries at the same hash is not judged again at a publish:
//!   failed on this build, no new run binds it ([`Tests::bindable`]),
//!   and the clax still takes versions.
//! - **Only a passed hash runs.** A hash binds into a new run or a page's
//!   registration only once its tests passed on this build
//!   ([`Tests::bindable`]): one accepted undecided ("publish anyway") is
//!   published and binds nothing, and no request runs its tests again on
//!   this build; after a new build, the current version's hash binds
//!   nothing until its suite, started once in the background by the first
//!   request that finds no result there, passes there. Only library tests run at a publish: a pack with none (no
//!   case, or evals alone) runs nothing and is kept `passed` with `total`
//!   0, and an eval is never listed in a report.
//! - **Refused.** A version with a failed case is refused `tests_failed`
//!   (400); one with no failed case and an undecided one, `tests_inconclusive`
//!   (409), each undecided pack with `accept`, the route that accepts it.
//!   The error object's `packs` lists each pack with a case that did not
//!   pass: `{pack, hash, build, passed, total, cases, more?, accept?}`, and
//!   each such case `{name, test, status, why?, expected, got, documents:
//!   {missing, unexpected, differ: [{path, expected, got}]}, logs, cut?}`.
//! - **Bounds.** Each value, message and log line is cut to
//!   [`clax_pack_run::MESSAGE_BYTES`] (a value over it is given as its JSON
//!   text, cut, in a string ending `…`); a pack's report, and the whole
//!   `packs`, to [`DETAIL_BYTES`] as JSON: the cases, document entries and
//!   log lines past it are left out, counted in `more` (cases) and `cut`
//!   (a case's entries).

use chrono::{DateTime, Utc};
use clax_bot_sandbox::Sandbox;
use clax_core::ArtifactId;
use clax_core::packs::{
    Bindable, CODE_TESTS_FAILED, CODE_TESTS_INCONCLUSIVE, PackRefused, VersionPack, VersionTree,
};
use clax_core::working::Clock;
use clax_core::{CoreError, Result};
use clax_pack::{Observed, Outcome, Status, ValidPack, Verdict};
use clax_pack_run::{MESSAGE_BYTES, build_key, cut};
use clax_store::Store;
use clax_store::pack_tests::TestStatus;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// What a refusal of undecided tests adds for a clax that does not exist
/// yet, which has nothing to accept them on.
pub const NEW_CLAX: &str = ". A new clax cannot accept its packs' undecided tests: publish it without the pack in clax.json's bot.packs, then list the pack in a later version and accept its tests there";

/// The most bytes of JSON a pack's report, and a refusal's `packs`, take:
/// 64 KiB. A pack's cases are not counted by any bound (each value, message
/// and log line is cut to [`MESSAGE_BYTES`], but a pack may hold any number
/// of cases), so this keeps one refusal, and the kept report a later
/// publish answers from, to a size a client reads whole. No existing bound
/// governs a refusal's size.
pub const DETAIL_BYTES: usize = 64 * 1024;

/// How many test results no version carries on this build are kept
/// (`clax_store::Store::keep_pack_test_result`'s `keep_others`): a refused
/// version's failed result, answered from at its next publish, and an
/// undecided one a person may accept ("publish anyway"). No existing bound
/// governs how many such rows are kept; this one keeps the table from
/// growing with every refused pack.
pub const KEPT_UNCARRIED: usize = 32;

/// The build a daemon keeps its packs' test results under:
/// [`clax_pack_run::build_key`] of [`crate::bot::sandbox_engine`].
#[must_use]
pub fn daemon_build() -> String {
    build_key(crate::bot::sandbox_engine())
}

/// A pack's cases, run and judged: by case name, in name order.
pub type CaseResults = Vec<(String, Verdict, Observed)>;

/// What runs a pack's cases.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait PackTests: Send + Sync {
    /// The build the results are kept under ([`clax_pack_run::build_key`]).
    fn build(&self) -> String;

    /// The longest one library test may keep its sandbox busy before the
    /// sandbox's watchdog stops it ([`Tests::budget`]): this build's
    /// [`crate::bot::sandbox_case_wall`] unless the runner says otherwise.
    fn case_wall(&self) -> Duration {
        crate::bot::sandbox_case_wall()
    }

    /// The library tests of `pack` named in `names`, run and judged;
    /// `packs` are the version's valid packs, those `pack` depends on
    /// among them (reference 8.10).
    async fn run(&self, pack: &ValidPack, packs: &[ValidPack], names: &[String]) -> CaseResults;
}

/// The sandbox [`SandboxTests`] runs the cases in, `Send + Sync` as
/// [`PackTests`] is: the sandbox itself natively; on a Worker, whose
/// sandbox holds JavaScript values, in a `SendWrapper`, as
/// `crate::bot::DriverRuns` keeps its driver.
#[cfg(not(target_arch = "wasm32"))]
type SharedSandbox = Arc<dyn Sandbox>;
#[cfg(target_arch = "wasm32")]
type SharedSandbox = send_wrapper::SendWrapper<Arc<dyn Sandbox>>;

#[cfg(not(target_arch = "wasm32"))]
fn shared(sandbox: Arc<dyn Sandbox>) -> SharedSandbox {
    sandbox
}

#[cfg(target_arch = "wasm32")]
fn shared(sandbox: Arc<dyn Sandbox>) -> SharedSandbox {
    send_wrapper::SendWrapper::new(sandbox)
}

/// The cases of a pack in a sandbox ([`clax_pack_run::run_cases`]).
pub struct SandboxTests {
    sandbox: SharedSandbox,
    build: String,
    /// [`PackTests::case_wall`] of `sandbox`.
    case_wall: Duration,
    /// The runtime the cases run on when the check is called off one: a
    /// store worker's thread.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    runtime: Option<clax_rt::Handle>,
}

impl SandboxTests {
    /// Cases run in `sandbox`, the engine named `engine`, on the runtime
    /// this is made on (when it is made on one).
    #[must_use]
    pub fn new(sandbox: Arc<dyn Sandbox>, engine: &str) -> SandboxTests {
        SandboxTests {
            sandbox: shared(sandbox),
            build: build_key(engine),
            case_wall: crate::bot::sandbox_case_wall(),
            // A store worker that runs the check is on no runtime.
            runtime: clax_rt::Handle::try_current().ok(),
        }
    }

    /// The same, a case's longest busy time `wall` (its sandbox's
    /// watchdog): for a sandbox that is not [`crate::bot::sandbox`], the
    /// Worker's.
    #[must_use]
    pub fn with_case_wall(self, wall: Duration) -> SandboxTests {
        SandboxTests {
            case_wall: wall,
            ..self
        }
    }

    /// The daemon's: [`crate::bot::sandbox`].
    #[must_use]
    pub fn for_daemon() -> SandboxTests {
        SandboxTests::new(crate::bot::sandbox(), crate::bot::sandbox_engine())
    }
}

/// The library tests of `pack` named in `names` undecided, for `why`.
pub fn undecided(pack: &ValidPack, names: &[String], why: &str) -> CaseResults {
    pack.cases
        .iter()
        .filter(|(name, _)| names.contains(name))
        .filter_map(|(name, case)| case.test().map(|t| (name, t)))
        .map(|(name, case)| {
            let observed = Observed {
                outcome: Err(("unavailable".to_string(), why.to_string())),
                documents: case.documents.clone(),
                logs: Vec::new(),
                inconclusive: Some(why.to_string()),
            };
            let verdict = clax_pack::judge_case(case, &observed);
            (name.clone(), verdict, observed)
        })
        .collect()
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl PackTests for SandboxTests {
    fn build(&self) -> String {
        self.build.clone()
    }

    fn case_wall(&self) -> Duration {
        self.case_wall
    }

    async fn run(&self, pack: &ValidPack, packs: &[ValidPack], names: &[String]) -> CaseResults {
        let (sandbox, owned, picked) = (Arc::clone(&self.sandbox), pack.clone(), names.to_vec());
        let deps = packs.to_vec();
        let job = move || async move {
            clax_pack_run::run_cases(sandbox.as_ref(), &owned, &deps, &picked).await
        };
        // A Worker has one event loop and no blocking pool: the cases run
        // in the check's own future.
        #[cfg(target_arch = "wasm32")]
        {
            job().await
        }
        // Awaited on a runtime: run there. A store worker's thread, or a
        // synchronous store method's, drives the check itself, so the
        // cases go to the runtime's blocking pool instead.
        #[cfg(not(target_arch = "wasm32"))]
        {
            if clax_rt::in_runtime() && !clax_core::content::driven_synchronously() {
                return job().await;
            }
            let Some(rt) = self.runtime.clone() else {
                return undecided(pack, names, "no runtime runs the cases here");
            };
            let on = rt.clone();
            match rt.spawn_blocking(move || on.block_on(job())).await {
                Ok(results) => results,
                Err(e) => undecided(pack, names, &format!("the cases' run ended early ({e})")),
            }
        }
    }
}

/// The tests step of a daemon's version check (see the [module
/// docs](self)).
#[derive(Clone)]
pub struct Tests {
    runner: Arc<dyn PackTests>,
    /// The store the results are kept in, which holds the check: weak, so
    /// neither keeps the other.
    store: Weak<Store>,
    /// The clock the suite's budget is measured on.
    clock: Arc<dyn Clock>,
    /// The publish's own deadline (`AppState::publish_timeout`).
    publish_timeout: Duration,
    /// The runtime a suite decided in the background runs on: the one the
    /// check was made on.
    runtime: Option<clax_rt::Handle>,
    /// The `(hash, build)` whose suite is being decided in the background:
    /// one suite at a time for each.
    deciding: Arc<Mutex<HashSet<(String, String)>>>,
}

impl Tests {
    /// Cases run by `runner`, their results kept in `store`, the suite
    /// bounded by a publish's `publish_timeout` on `clock`
    /// ([`Tests::budget`]).
    #[must_use]
    pub fn new(
        runner: Arc<dyn PackTests>,
        store: &Arc<Store>,
        clock: Arc<dyn Clock>,
        publish_timeout: Duration,
    ) -> Tests {
        Tests {
            runner,
            store: Arc::downgrade(store),
            clock,
            publish_timeout,
            runtime: clax_rt::Handle::try_current().ok(),
            deciding: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// A daemon's: [`SandboxTests::for_daemon`] over `state`'s store, its
    /// clock (`AppState::question_clock`) and its publish deadline
    /// (`AppState::publish_timeout`).
    #[must_use]
    pub fn for_daemon(state: &clax_http::state::AppState) -> Tests {
        Tests::new(
            Arc::new(SandboxTests::for_daemon()),
            &state.store,
            state.question_clock.clone(),
            state.publish_timeout,
        )
    }

    /// How long a version's suite may take: the publish's deadline less the
    /// longest one library test may take, run [`clax_pack_run::ATTEMPTS`]
    /// times (each to the sandbox's watchdog, [`PackTests::case_wall`]), so the
    /// case under way when the budget runs out still ends inside the
    /// publish's deadline. A case not started by then is undecided.
    #[must_use]
    pub fn budget(&self) -> Duration {
        let attempts = self
            .runner
            .case_wall()
            .saturating_mul(clax_pack_run::ATTEMPTS);
        self.publish_timeout.saturating_sub(attempts)
    }

    /// The library tests of `pack`, one at a time while the suite's budget
    /// lasts from `started`; those not started after it are undecided.
    async fn run_within(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        started: DateTime<Utc>,
    ) -> CaseResults {
        let budget = self.budget();
        let names: Vec<String> = pack
            .cases
            .iter()
            .filter(|(_, c)| c.test().is_some())
            .map(|(n, _)| n.clone())
            .collect();
        let mut out = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let spent = (self.clock.now() - started).to_std().unwrap_or_default();
            if spent >= budget {
                let why = format!(
                    "not run: the suite outlasted its {} s (the publish's {} s, less the longest two attempts of one case)",
                    budget.as_secs(),
                    self.publish_timeout.as_secs()
                );
                out.extend(undecided(pack, &names[i..], &why));
                break;
            }
            out.extend(
                self.runner
                    .run(pack, packs, std::slice::from_ref(name))
                    .await,
            );
        }
        out
    }

    /// The build these tests keep their results under.
    #[must_use]
    pub fn build(&self) -> String {
        self.runner.build()
    }

    /// Whether `pack`, at version `n` of `id`, may bind into a new run on
    /// this build
    /// (`VersionCheck::bindable`): only when its result here is `passed`.
    /// `failed` is [`Bindable::Failed`], and `inconclusive` (accepted or
    /// not) [`Bindable::Inconclusive`]: neither is run again by a request,
    /// only by a publish that runs the hash's tests. With no result on
    /// this build (a new build, or one pruned) it is
    /// [`Bindable::Undecided`], and its suite is decided in the
    /// background, once for each hash and build however many requests ask,
    /// so a later request finds it: its files read from version `n`, run
    /// under the same budget as a publish's, kept as a publish keeps it.
    ///
    /// # Errors
    /// The store's.
    pub fn bindable(&self, id: &ArtifactId, n: u32, pack: &VersionPack) -> Result<Bindable> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let build = self.runner.build();
        match st.pack_test_result(&pack.hash, &pack.clax_pack, &build)? {
            Some(r) => Ok(match r.status {
                TestStatus::Passed => Bindable::Binds,
                TestStatus::Failed => Bindable::Failed,
                TestStatus::Inconclusive => Bindable::Inconclusive,
            }),
            None => {
                self.decide_later(&st, id, n, pack, build)?;
                Ok(Bindable::Undecided)
            }
        }
    }

    /// Starts deciding `pack`'s suite on `build` in the background, unless
    /// it is being decided already, a result is kept for it on `build`
    /// (one kept since the caller read none), or no runtime is at hand.
    fn decide_later(
        &self,
        st: &Store,
        id: &ArtifactId,
        n: u32,
        pack: &VersionPack,
        build: String,
    ) -> Result<()> {
        let Some(rt) = self.runtime.clone() else {
            return Ok(());
        };
        let key = (pack.hash.clone(), build.clone());
        if !self.deciding.lock().unwrap().insert(key.clone()) {
            return Ok(());
        }
        // A suite keeps its result before it leaves `deciding`: read again
        // once the key is held, a suite that ended since the caller's read
        // is not started again.
        let kept = st.pack_test_result(&pack.hash, &pack.clax_pack, &build);
        if !matches!(kept, Ok(None)) {
            self.deciding.lock().unwrap().remove(&key);
            return kept.map(|_| ());
        }
        let (me, id, pack) = (self.clone(), id.clone(), pack.clone());
        rt.spawn(async move {
            if let Err(e) = me.decide(&id, n, &pack, &build).await {
                tracing::warn!(
                    "the tests of the pack {} at {} on {build} were not decided: {e}",
                    pack.name,
                    pack.hash
                );
            }
            me.deciding.lock().unwrap().remove(&key);
        });
        Ok(())
    }

    /// Runs and keeps `pack`'s suite on `build`, its files read from
    /// version `n` of `id`.
    async fn decide(&self, id: &ArtifactId, n: u32, pack: &VersionPack, build: &str) -> Result<()> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let (report, _) = crate::packs::check_version(&st, id, n).await?;
        let Some(v) = report
            .valid
            .iter()
            .find(|v| v.name == pack.name && v.hash.to_string() == pack.hash)
        else {
            return Ok(());
        };
        let results = self.run_within(v, &report.valid, self.clock.now()).await;
        let (status, report) = report_of(v, build, &results);
        st.keep_pack_test_result(
            &pack.hash,
            &pack.clax_pack,
            build,
            status,
            &report,
            KEPT_UNCARRIED,
        )?;
        Ok(())
    }

    /// Passes `packs`, those `tree` carries, when each passed its cases on
    /// this build (or its undecided result was accepted for the artifact);
    /// else the version's refusal. `valid` gives the packs as the static
    /// checks read them, asked only when a pack's cases must run.
    ///
    /// # Errors
    /// [`CODE_TESTS_FAILED`] or [`CODE_TESTS_INCONCLUSIVE`]
    /// ([`CoreError::PackRefused`]); the store's; `valid`'s.
    pub async fn check(
        &self,
        tree: &VersionTree<'_>,
        packs: &[VersionPack],
        valid: impl AsyncFnOnce() -> Result<Vec<ValidPack>>,
    ) -> Result<()> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let build = self.runner.build();
        let started = self.clock.now();
        let mut refused: Vec<(TestStatus, Value)> = Vec::new();
        let mut to_run: Vec<&VersionPack> = Vec::new();
        // A pack the clax carries now (for a fork, its source does), at
        // the same hash, was let in by an earlier publish: it is not
        // judged again here. Failed on this build, it is out of force
        // alone (`Tests::bindable`), and the clax still takes versions.
        let exists = st.get_artifact(tree.artifact)?.is_some();
        let now = if exists {
            Some(tree.artifact)
        } else {
            tree.source
        };
        let mut carried = HashSet::new();
        if let Some(now) = now
            && let Some(a) = st.get_artifact(now)?
        {
            carried.extend(
                st.version_packs(now, a.current_version)?
                    .into_iter()
                    .map(|p| p.hash),
            );
        }
        for p in packs.iter().filter(|p| !carried.contains(&p.hash)) {
            let accepted =
                || st.pack_tests_accepted_for(tree.artifact, tree.source, &p.hash, &build);
            match st.pack_test_result(&p.hash, &p.clax_pack, &build)? {
                Some(r) if r.status == TestStatus::Passed => {}
                Some(r) if r.status == TestStatus::Failed => refused.push((r.status, r.report)),
                _ if accepted()? => {}
                // A pushed commit checked again answers from what was kept.
                Some(r) if tree.kept_only => refused.push((r.status, r.report)),
                _ => to_run.push(p),
            }
        }
        if !to_run.is_empty() {
            let valid = valid().await?;
            for p in to_run {
                let v = valid.iter().find(|v| v.name == p.name).ok_or_else(|| {
                    CoreError::invalid(
                        "internal",
                        format!("the pack {} passed and could not be read again", p.name),
                    )
                })?;
                let results = self.run_within(v, &valid, started).await;
                let (status, report) = report_of(v, &build, &results);
                let kept = st.keep_pack_test_result(
                    &p.hash,
                    &p.clax_pack,
                    &build,
                    status,
                    &report,
                    KEPT_UNCARRIED,
                )?;
                if kept.status != TestStatus::Passed {
                    refused.push((kept.status, kept.report));
                }
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        refused.sort_by(|a, b| a.1["pack"].as_str().cmp(&b.1["pack"].as_str()));
        // Where an undecided result is accepted: the artifact, or for a
        // fork the source it carries acceptances from (`now`); a new clax
        // has none.
        Err(refusal(now, refused))
    }
}

/// `v` cut to [`MESSAGE_BYTES`] as JSON: itself, or its JSON text cut, in
/// a string ending `…`.
fn cut_value(v: &Value) -> Value {
    let text = v.to_string();
    if text.len() <= MESSAGE_BYTES {
        v.clone()
    } else {
        Value::String(format!("{}…", cut(&text)))
    }
}

/// The bytes of `v` as JSON.
fn size(v: &Value) -> usize {
    v.to_string().len()
}

/// What is left of [`DETAIL_BYTES`].
struct Room(usize);

impl Room {
    /// Takes `v`'s bytes when they fit.
    fn take(&mut self, v: &Value) -> bool {
        let n = size(v) + 1;
        if n > self.0 {
            return false;
        }
        self.0 -= n;
        true
    }
}

/// One case that did not pass, as a refusal shows it, within `room`;
/// `None` when not even its header fits.
fn case_entry(
    pack: &ValidPack,
    name: &str,
    v: &Verdict,
    o: &Observed,
    room: &mut Room,
) -> Option<Value> {
    let mut c = json!({
        "name": name,
        "test": pack.cases.get(name).and_then(|c| c.test()).map(|t| t.test.as_str()),
        "status": if v.status == Status::Inconclusive { "inconclusive" } else { "failed" },
        "expected": match &v.expected {
            Outcome::Result(r) => json!({"result": cut_value(r)}),
            Outcome::Error(code) => json!({"error": code}),
        },
        "got": match &v.got {
            Ok(r) => json!({"result": cut_value(r)}),
            Err((code, message)) => json!({"error": {"code": code, "message": cut(message)}}),
        },
    });
    if v.status == Status::Inconclusive {
        c["why"] = json!(v.why.as_deref().map(cut));
    }
    // The header with the members filled below, empty, and the most its
    // count of entries left out can take.
    let entries = v.documents.missing.len()
        + v.documents.unexpected.len()
        + v.documents.differ.len()
        + o.logs.len();
    let mut frame = c.clone();
    frame["documents"] = json!({"missing": [], "unexpected": [], "differ": []});
    frame["logs"] = json!([]);
    frame["cut"] = json!(entries);
    if !room.take(&frame) {
        return None;
    }
    let mut left_out = 0usize;
    let mut fit = |item: Value, room: &mut Room| -> Option<Value> {
        if room.take(&item) {
            Some(item)
        } else {
            left_out += 1;
            None
        }
    };
    let missing: Vec<Value> = v
        .documents
        .missing
        .iter()
        .filter_map(|p| fit(json!(p), room))
        .collect();
    let unexpected: Vec<Value> = v
        .documents
        .unexpected
        .iter()
        .filter_map(|p| fit(json!(p), room))
        .collect();
    let differ: Vec<Value> = v
        .documents
        .differ
        .iter()
        .filter_map(|d| {
            let item = json!({"path": d.path, "expected": cut_value(&Value::Object(d.expected.clone())),
                              "got": cut_value(&Value::Object(d.got.clone()))});
            fit(item, room)
        })
        .collect();
    let logs: Vec<Value> = o
        .logs
        .iter()
        .filter_map(|l| fit(json!(cut(l)), room))
        .collect();
    c["documents"] = json!({"missing": missing, "unexpected": unexpected, "differ": differ});
    c["logs"] = json!(logs);
    if left_out > 0 {
        c["cut"] = json!(left_out);
    }
    Some(c)
}

/// A pack's status on `results`, and its report (see the [module
/// docs](self)): failed when a case failed, else inconclusive when one
/// could not be decided, else passed.
fn report_of(
    pack: &ValidPack,
    build: &str,
    results: &[(String, Verdict, Observed)],
) -> (TestStatus, Value) {
    let count = |s: Status| results.iter().filter(|(_, v, _)| v.status == s).count();
    let status = if count(Status::Failed) > 0 {
        TestStatus::Failed
    } else if count(Status::Inconclusive) > 0 {
        TestStatus::Inconclusive
    } else {
        TestStatus::Passed
    };
    let mut report = json!({
        "pack": pack.name, "hash": pack.hash.to_string(), "build": build,
        "passed": count(Status::Passed), "total": results.len(),
    });
    let mut frame = report.clone();
    frame["cases"] = json!([]);
    frame["more"] = json!(results.len());
    let mut room = Room(DETAIL_BYTES.saturating_sub(size(&frame)));
    let (mut cases, mut more) = (Vec::new(), 0usize);
    for (name, v, o) in results
        .iter()
        .filter(|(_, v, _)| v.status != Status::Passed)
    {
        match case_entry(pack, name, v, o, &mut room) {
            Some(c) => cases.push(c),
            None => more += 1,
        }
    }
    report["cases"] = json!(cases);
    if more > 0 {
        report["more"] = json!(more);
    }
    (status, report)
}

/// One pack's report as a sentence: `packs/board: 1 of 2 tests failed
/// (move-to-doing)`.
fn sentence(report: &Value) -> String {
    let names = |status: &str| -> Vec<&str> {
        report["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["status"] == status)
            .filter_map(|c| c["name"].as_str())
            .collect()
    };
    let total = report["total"].as_u64().unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    for (status, says) in [
        ("failed", "failed"),
        ("inconclusive", "could not be decided"),
    ] {
        let named = names(status);
        if named.is_empty() {
            continue;
        }
        let lead = if parts.is_empty() {
            format!("{} of {total} tests", named.len())
        } else {
            named.len().to_string()
        };
        parts.push(format!("{lead} {says} ({})", named.join(", ")));
    }
    let mut s = format!(
        "packs/{}: {}",
        report["pack"].as_str().unwrap_or(""),
        parts.join(", ")
    );
    if let Some(more) = report["more"].as_u64() {
        s.push_str(&format!(" and {more} more not listed"));
    }
    s
}

/// The refusal of a version whose packs' reports are `refused`: the
/// accept route added to each undecided pack's, the reports fitted to
/// [`DETAIL_BYTES`] (a report past it given as its header and `more`).
fn refusal(accept_on: Option<&ArtifactId>, refused: Vec<(TestStatus, Value)>) -> CoreError {
    let failed = refused.iter().any(|(s, _)| *s == TestStatus::Failed);
    let undecided = refused.iter().any(|(s, _)| *s == TestStatus::Inconclusive);
    let mut message = refused
        .iter()
        .map(|(_, r)| sentence(r))
        .collect::<Vec<_>>()
        .join("; ");
    if undecided && accept_on.is_none() {
        message.push_str(NEW_CLAX);
    }
    let message = cut(&message);
    let mut room = Room(DETAIL_BYTES);
    let packs: Vec<Value> = refused
        .into_iter()
        .map(|(status, mut r)| {
            if let (TestStatus::Inconclusive, Some(on)) = (status, accept_on) {
                let hash = r["hash"].as_str().unwrap_or("").to_string();
                r["accept"] = json!({
                    "method": "PUT",
                    "path": format!("/api/artifacts/{on}/pack-tests/{hash}"),
                });
            }
            if room.take(&r) {
                return r;
            }
            let listed = r["cases"].as_array().map_or(0, Vec::len) as u64;
            let more = r["more"].as_u64().unwrap_or(0) + listed;
            r["cases"] = json!([]);
            r["more"] = json!(more);
            room.take(&r);
            r
        })
        .collect();
    let mut detail = serde_json::Map::new();
    detail.insert("packs".into(), Value::Array(packs));
    PackRefused {
        code: if failed {
            CODE_TESTS_FAILED
        } else {
            CODE_TESTS_INCONCLUSIVE
        },
        message,
        detail,
    }
    .into()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
