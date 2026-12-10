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
//!   carries it, and so at each later publish of the clax until its
//!   cases can be decided: nothing accepts undecided tests, and such a
//!   version is refused. A pack the clax's current version (for a fork, its
//!   source's) carries at the same hash is never refused at a publish:
//!   failed on this build, no new run binds it ([`Tests::bindable`]),
//!   and the clax still takes versions. One the clax's current version
//!   carries with no decided result on this build (inconclusive, or none
//!   kept) has its cases run again at each publish, a
//!   republish of the same files included, within the publish's budget,
//!   when whoever answers for the clax can be charged for it;
//!   a fork runs nothing for its source's packs.
//! - **Only a passed hash runs.** A hash binds into a new run or a page's
//!   registration only once its tests passed on this build
//!   ([`Tests::bindable`]): no request runs an undecided hash's tests
//!   again on this build, only the clax's next publish; after a new build, the
//!   current version's hash binds nothing until its suite, started once in
//!   the background by the first request that finds no result there (or
//!   run by the clax's next publish), passes there. Only library tests run at a publish: a pack with none (no
//!   case, or evals alone) runs nothing and is kept `passed` with `total`
//!   0, and an eval is never listed in a report.
//! - **Charged.** Test compute is metered like any other: each pack's
//!   cases' compute (`clax_pack_run::LibraryUsage::compute`, CPU at the
//!   service's memory) is charged on its tests line
//!   (`clax_store::credits::tests_line`, `tests.compute.<pack>`) to who
//!   pays for the suite ([`Payer`]). A pack a version brings (new, or
//!   changed by it) is paid for by the person the publish acts for (an
//!   agent's person), or the ClaxBot run whose `draft.publish` made the
//!   version (on its step), or, for a version Clax made itself, whoever
//!   answers for the clax (on a hosted Clax its maker, on a person's own
//!   the owner): a payer whose week's credits are used up (and not
//!   unenforced) is refused `credits_exhausted` before any case runs, as a
//!   run is. A carried pack's run again, and the background suite of a new
//!   build, are the clax's own: whoever answers for it pays, never a
//!   collaborator who published; when they cannot be charged, that suite
//!   is not run (the publish goes on, the pack stays undecided and binds
//!   nothing) and the next publish, or request, that finds it undecided
//!   tries again. A ClaxBot run's `draft.publish` runs no carried pack's
//!   cases either (a script's host call runs no case: a new or changed
//!   pack's are a candidate's checks, `crate::candidates`), and leaves
//!   such a pack as it is, in the same way. The key source is the payer's
//!   (`Store::key_source_of`), as a library call's is: on a person's own
//!   key a line that applies to the instance's key alone is recorded and
//!   not billed. A kept result runs nothing, and charges nothing.
//! - **Refused.** A version with a failed case is refused `tests_failed`
//!   (400); one with no failed case and an undecided one, `tests_inconclusive`
//!   (409): the person fixes the case or the library, or publishes again
//!   when the suite can be decided.
//!   The error object's `packs` lists each pack with a case that did not
//!   pass: `{pack, hash, build, passed, total, cases, more?}`, and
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
    Bindable, CODE_TESTS_FAILED, CODE_TESTS_INCONCLUSIVE, PackRefused, Payer, VersionPack,
    VersionTree,
};
use clax_core::working::Clock;
use clax_core::{CoreError, Result};
use clax_pack::{Observed, Outcome, Status, ValidPack, Verdict};
use clax_pack_run::{MESSAGE_BYTES, build_key, cut};
use clax_store::Store;
use clax_store::pack_tests::TestStatus;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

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
/// undecided one. No existing bound
/// governs how many such rows are kept; this one keeps the table from
/// growing with every refused pack.
pub const KEPT_UNCARRIED: usize = 32;

/// The build a daemon keeps its packs' test results under:
/// [`clax_pack_run::build_key`] of [`crate::bot::sandbox_engine`].
#[must_use]
pub fn daemon_build() -> String {
    build_key(crate::bot::sandbox_engine())
}

/// The build `st`'s installed check keeps and reads its packs' test
/// results under (`Store::pack_tests_build`, its runner's), or
/// [`daemon_build`] when the check runs no tests: what a start and the
/// packs read read.
#[must_use]
pub fn kept_build(st: &Store) -> String {
    st.pack_tests_build().unwrap_or_else(daemon_build)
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

    /// [`PackTests::run`], with the compute its cases used, in script
    /// compute's base (MiB·ms, `clax_pack_run::LibraryUsage::compute`):
    /// what the suite is charged, its cases' services run for `payer`, the
    /// person key whose share of a bounded sandbox they draw on
    /// (`clax_pack_run::run_cases_for`). A runner that measures nothing
    /// answers 0.
    async fn run_metered(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        names: &[String],
        _payer: Option<&str>,
    ) -> (CaseResults, i64) {
        (self.run(pack, packs, names).await, 0)
    }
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
        self.run_metered(pack, packs, names, None).await.0
    }

    async fn run_metered(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        names: &[String],
        payer: Option<&str>,
    ) -> (CaseResults, i64) {
        let (sandbox, owned, picked) = (Arc::clone(&self.sandbox), pack.clone(), names.to_vec());
        let (deps, person) = (packs.to_vec(), payer.map(str::to_string));
        let job = move || async move {
            clax_pack_run::run_cases_metered(
                sandbox.as_ref(),
                &owned,
                &deps,
                &picked,
                person.as_deref(),
            )
            .await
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
                return (undecided(pack, names, "no runtime runs the cases here"), 0);
            };
            let on = rt.clone();
            match rt.spawn_blocking(move || on.block_on(job())).await {
                Ok(ran) => ran,
                Err(e) => (
                    undecided(pack, names, &format!("the cases' run ended early ({e})")),
                    0,
                ),
            }
        }
    }
}

/// What one suite holds while it runs ([`Tests::run_one`]).
type SuiteLock = Arc<tokio::sync::Mutex<()>>;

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
    /// one suite at a time for each; one that could not be decided stays.
    deciding: Arc<Mutex<HashSet<(String, String)>>>,
    /// The `(hash, build)` whose suite a candidate's check runs now, each
    /// with the lock it holds meanwhile ([`Tests::run_one`]).
    suites: Arc<Mutex<HashMap<(String, String), SuiteLock>>>,
    /// Whether the daemon is hosted: who answers for a clax, and so pays
    /// for a suite no person made, is then its maker ([`Tests::answerer`]).
    hosted: bool,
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
            suites: Arc::default(),
            hosted: false,
        }
    }

    /// These tests, on a hosted daemon when `hosted` ([`Tests::answerer`]).
    #[must_use]
    pub fn hosted(self, hosted: bool) -> Tests {
        Tests { hosted, ..self }
    }

    /// Who answers for clax `id`, and so pays for a suite no person or run
    /// made: on a hosted daemon its maker (`artifacts.person`, the owner
    /// when none), on a person's own Clax the owner.
    ///
    /// # Errors
    /// The store's.
    pub fn answerer(&self, st: &Store, id: &ArtifactId) -> Result<String> {
        let owner = clax_store::roles::OWNER.to_string();
        if !self.hosted {
            return Ok(owner);
        }
        Ok(st.artifact_maker(id)?.unwrap_or(owner))
    }

    /// That `payer` can pay for a suite: refused `credits_exhausted`, the
    /// refusal a run's start gives (`routes::bot::refused_error`), when
    /// their week's credits are used up and their usage is enforced.
    ///
    /// # Errors
    /// As above; the store's.
    fn admit(st: &Store, payer: &Payer) -> Result<()> {
        let person = payer.person();
        if !Tests::can_pay(st, person)? {
            return Err(crate::routes::bot::refused_error(
                st,
                person,
                "credits_exhausted",
            )?);
        }
        Ok(())
    }

    /// Whether `person` can be charged for a suite now: their week's
    /// credits are not used up, or their usage is unenforced.
    ///
    /// # Errors
    /// The store's.
    fn can_pay(st: &Store, person: &str) -> Result<bool> {
        Ok(st.flags_of(person)?.claxbot_unenforced || !st.week_usage_now(person)?.exhausted)
    }

    /// Charges `payer` `compute` (MiB·ms) of `p`'s cases on its tests line,
    /// at their key source, and keeps the result its suite came to
    /// (`status`, `report`) on `build`, in one transaction
    /// (`Store::charge_and_keep_pack_test_result`): a suite is never
    /// charged without its result kept, nor kept without its charge. Every
    /// suite a version check runs is charged here. Answers the credits
    /// charged and the result kept after.
    ///
    /// # Errors
    /// The store's.
    fn charge_and_keep(
        st: &Store,
        payer: &Payer,
        p: &VersionPack,
        build: &str,
        compute: i64,
        status: TestStatus,
        report: &Value,
    ) -> Result<(i64, clax_store::pack_tests::TestResult)> {
        let usage = if compute > 0 {
            vec![clax_store::credits::Metered::new(
                clax_store::credits::tests_line(&p.name),
                compute,
                st.key_source_of(payer.person())?,
            )]
        } else {
            Vec::new()
        };
        st.charge_and_keep_pack_test_result(
            payer,
            &usage,
            &p.hash,
            &p.clax_pack,
            build,
            status,
            report,
            KEPT_UNCARRIED,
        )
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
        .hosted(state.hosted.is_some())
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
    /// With the compute they used ([`PackTests::run_metered`]).
    async fn run_within(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        started: DateTime<Utc>,
        payer: &Payer,
    ) -> (CaseResults, i64) {
        let budget = self.budget();
        let names: Vec<String> = pack
            .cases
            .iter()
            .filter(|(_, c)| c.test().is_some())
            .map(|(n, _)| n.clone())
            .collect();
        let (mut out, mut compute) = (Vec::new(), 0i64);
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
            let (ran, used) = self
                .runner
                .run_metered(
                    pack,
                    packs,
                    std::slice::from_ref(name),
                    Some(payer.person()),
                )
                .await;
            out.extend(ran);
            compute = compute.saturating_add(used);
        }
        (out, compute)
    }

    /// The build these tests keep their results under.
    #[must_use]
    pub fn build(&self) -> String {
        self.runner.build()
    }

    /// Whether `pack`, at version `n` of `id`, may bind into a new run on
    /// this build
    /// (`VersionCheck::bindable`): only when its result here is `passed`.
    /// `failed` is [`Bindable::Failed`], and `inconclusive`
    /// [`Bindable::Inconclusive`]: neither is run again by a request;
    /// an inconclusive one is run again by the clax's next publish. With no
    /// result on this build (a new build, or one pruned) it is
    /// [`Bindable::Undecided`], and its suite is decided in the
    /// background, once for each hash and build however many requests ask,
    /// so a later request finds it: its files read from version `n`, run
    /// under the same budget as a publish's, kept as a publish keeps it; a
    /// pack this build's static checks no longer let in from those files is
    /// kept `failed`, its report the refusals. A suite whose answerer
    /// cannot be charged is not started and leaves nothing behind: the
    /// next request that finds no result tries again. A suite that could
    /// not be decided (the store's error) is not started again until the
    /// process is.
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

    /// Whether the suite of the pack at `hash` is being decided on `build`
    /// in the background, or was left so by a store error.
    #[must_use]
    pub fn deciding(&self, hash: &str, build: &str) -> bool {
        self.deciding
            .lock()
            .unwrap()
            .contains(&(hash.to_string(), build.to_string()))
    }

    /// Starts deciding `pack`'s suite on `build` in the background, unless
    /// it is being decided already, a result is kept for it on `build`
    /// (one kept since the caller read none), whoever answers for clax
    /// `id` cannot be charged for it now, or no runtime is at hand.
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
        // An answerer who cannot be charged starts nothing and leaves no
        // mark, so a later request asks again.
        let payable = self
            .answerer(st, id)
            .and_then(|who| Tests::can_pay(st, &who));
        if !matches!(payable, Ok(true)) {
            self.deciding.lock().unwrap().remove(&key);
            return payable.map(|_| ());
        }
        let (me, id, pack) = (self.clone(), id.clone(), pack.clone());
        rt.spawn(async move {
            match me.decide(&id, n, &pack, &build).await {
                // Decided, or not charged after all (the answerer's credits
                // ran out since): either way no longer being decided.
                Ok(_) => {
                    me.deciding.lock().unwrap().remove(&key);
                }
                // Left in `deciding`: not tried again by every request, only
                // once this process is started again.
                Err(e) => tracing::warn!(
                    "the tests of the pack {} at {} on {build} were not decided, and are not tried again until Clax restarts: {e}",
                    pack.name,
                    pack.hash
                ),
            }
        });
        Ok(())
    }

    /// Runs and keeps `pack`'s suite on `build`, its files read from
    /// version `n` of `id`: whether it was decided, `false` when whoever
    /// answers for the clax could not be charged, nothing run or kept.
    /// It is recorded as a check of version `n` (`cases:<pack>`,
    /// `clax_store::candidates`): started before its cases run and decided
    /// with their result and cost, or `skipped` when nobody could pay.
    async fn decide(
        &self,
        id: &ArtifactId,
        n: u32,
        pack: &VersionPack,
        build: &str,
    ) -> Result<bool> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let checked = crate::packs::check_version(&st, id, n).await?;
        let report = &checked.0;
        let ctx = clax_core::audit::AuditCtx::DAEMON;
        let check = st.start_version_check(
            &ctx,
            id,
            n,
            &clax_store::candidates::NewCheck::cases(&pack.name, &pack.hash, build),
        )?;
        let (status, report, cost) = match report
            .valid
            .iter()
            .find(|v| v.name == pack.name && v.hash.to_string() == pack.hash)
        {
            Some(v) => {
                // No publish made it: whoever answers for the clax pays,
                // and a suite they cannot pay for is not started.
                let payer = Payer::Person(self.answerer(&st, id)?);
                if !Tests::can_pay(&st, payer.person())? {
                    st.decide_check(&ctx, &check.id, &skipped())?;
                    return Ok(false);
                }
                let (results, compute) = self
                    .run_within(v, &report.valid, self.clock.now(), &payer)
                    .await;
                let (status, report) = report_of(v, build, &results);
                let (credits, _) =
                    Tests::charge_and_keep(&st, &payer, pack, build, compute, status, &report)?;
                (status, report, Some((compute, credits, payer)))
            }
            // This build's static checks no longer let the pack in: decided
            // failed, from those checks, so it binds nothing until it is
            // fixed and published again. Nothing ran, so nothing is charged.
            None => {
                let report = statically_refused(pack, build, report);
                st.keep_pack_test_result(
                    &pack.hash,
                    &pack.clax_pack,
                    build,
                    TestStatus::Failed,
                    &report,
                    KEPT_UNCARRIED,
                )?;
                (TestStatus::Failed, report, None)
            }
        };
        st.decide_check(&ctx, &check.id, &check_result(status, &report, cost))?;
        Ok(true)
    }

    /// Who pays for `tree`'s cases: its payer, else whoever answers for
    /// the clax (the owner for a clax not made yet).
    ///
    /// # Errors
    /// The store's.
    fn payer_of(&self, st: &Store, tree: &VersionTree<'_>) -> Result<Payer> {
        Ok(match &tree.payer {
            Some(p) => p.clone(),
            None if st.get_artifact(tree.artifact)?.is_some() => {
                Payer::Person(self.answerer(st, tree.artifact)?)
            }
            None => Payer::Person(clax_store::roles::OWNER.to_string()),
        })
    }

    /// The packs of `packs`, those `tree` carries, whose cases must run
    /// before it is accepted (`VersionCheck::due`), running none: each it
    /// brings in or changes (not carried at the same hash from the clax's
    /// current version, or its source's) with no decided result on this
    /// build. A carried pack is never due, as it is never refused.
    ///
    /// # Errors
    /// The version's refusal when a pack's kept result is failed (or, for
    /// a pushed commit checked again, undecided), as [`Tests::check`]
    /// gives it; `credits_exhausted` when some are due and who pays
    /// cannot; the store's.
    pub fn due(&self, tree: &VersionTree<'_>, packs: &[VersionPack]) -> Result<Vec<VersionPack>> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let build = self.runner.build();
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
        let (mut due, mut refused) = (Vec::new(), Vec::new());
        for p in packs {
            if carried.contains(&p.hash) {
                continue;
            }
            match st.pack_test_result(&p.hash, &p.clax_pack, &build)? {
                Some(r) if r.status == TestStatus::Passed => {}
                Some(r) if r.status == TestStatus::Failed => refused.push((r.status, r.report)),
                Some(r) if tree.kept_only => refused.push((r.status, r.report)),
                _ => due.push(p.clone()),
            }
        }
        if !refused.is_empty() {
            refused.sort_by(|a, b| a.1["pack"].as_str().cmp(&b.1["pack"].as_str()));
            return Err(refusal(refused));
        }
        if !due.is_empty() {
            Tests::admit(&st, &self.payer_of(&st, tree)?)?;
        }
        Ok(due)
    }

    /// Runs `v`'s cases (`p` as the version carries it) for `tree`, one
    /// of its due packs, within the suite's budget from `started`,
    /// charges who pays, and keeps the result as [`Tests::check`] does.
    /// Results are kept by pack hash and build, so a decided result kept
    /// for `p` on this build (another candidate's, or this one's before
    /// its process stopped) answers it, running and charging nothing. One
    /// suite runs at a time for each hash and build in this process, so a
    /// second candidate carrying the same pack waits for the first's
    /// result instead of paying for its own. The charge and the kept
    /// result are written in one transaction
    /// (`Store::charge_and_keep_pack_test_result`), so a process stopped
    /// between the two neither charges twice nor keeps a result unpaid.
    ///
    /// # Errors
    /// `credits_exhausted` when who pays cannot; the store's.
    pub async fn run_one(
        &self,
        tree: &VersionTree<'_>,
        p: &VersionPack,
        v: &ValidPack,
        valid: &[ValidPack],
        started: DateTime<Utc>,
    ) -> Result<clax_core::packs::CasesRun> {
        let st = self.store.upgrade().ok_or(CoreError::TaskFailed)?;
        let build = self.runner.build();
        let decided = |st: &Store| -> Result<Option<clax_store::pack_tests::TestResult>> {
            Ok(st
                .pack_test_result(&p.hash, &p.clax_pack, &build)?
                .filter(|r| r.status != TestStatus::Inconclusive))
        };
        if let Some(kept) = decided(&st)? {
            return Ok(cases_run(&kept, 0, 0));
        }
        let suite = self.suite(&p.hash, &build);
        let _running = suite.lock().await;
        if let Some(kept) = decided(&st)? {
            return Ok(cases_run(&kept, 0, 0));
        }
        let payer = self.payer_of(&st, tree)?;
        Tests::admit(&st, &payer)?;
        let (results, compute) = self.run_within(v, valid, started, &payer).await;
        let (status, report) = report_of(v, &build, &results);
        let (credits_milli, kept) =
            Tests::charge_and_keep(&st, &payer, p, &build, compute, status, &report)?;
        Ok(cases_run(&kept, compute, credits_milli))
    }

    /// The lock one suite of the pack at `hash` on `build` holds while it
    /// runs in this process ([`Tests::run_one`]).
    fn suite(&self, hash: &str, build: &str) -> SuiteLock {
        let mut suites = self.suites.lock().unwrap();
        // A lock nobody holds or waits on goes: the map holds the suites
        // running now.
        suites.retain(|_, l| Arc::strong_count(l) > 1);
        suites
            .entry((hash.to_string(), build.to_string()))
            .or_default()
            .clone()
    }

    /// Passes `packs`, those `tree` carries, when each passed its cases on
    /// this build; else the version's refusal. `valid` gives the packs as the static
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
        // Each pack whose cases run, and whether the clax carries it now.
        let mut to_run: Vec<(&VersionPack, bool)> = Vec::new();
        // A pack the clax carries now (for a fork, its source does), at
        // the same hash, was let in by an earlier publish: it is never
        // refused here. Failed on this build, it is out of force alone
        // (`Tests::bindable`), and the clax still takes versions. One the
        // clax itself carries with no decided result on this build
        // (inconclusive, or none kept) has its cases run
        // again, the result kept for `Tests::bindable`; a fork's, carried
        // from its source, runs nothing.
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
        for p in packs {
            let kept = st.pack_test_result(&p.hash, &p.clax_pack, &build)?;
            if carried.contains(&p.hash) {
                // A pushed commit checked again runs nothing, nor does a
                // ClaxBot run's publish, which never runs a case inside its
                // script's host call: the pack stays undecided, for the
                // next publish or the background suite to decide.
                let decided = kept
                    .as_ref()
                    .is_some_and(|r| r.status != TestStatus::Inconclusive);
                let scripted = matches!(tree.payer, Some(Payer::Run { .. }));
                if exists && !tree.kept_only && !decided && !scripted {
                    to_run.push((p, true));
                }
                continue;
            }
            // A candidate's acceptance: answered from what its own checks
            // decided on this build, else from a decided result kept on
            // it. Nothing runs, so nothing is charged again, whatever was
            // pruned since its checks.
            if let Some(checked) = tree.checked {
                if let Some(r) = accepted_on(checked.get(&p.hash), kept, p, &build) {
                    refused.push(r);
                }
                continue;
            }
            match kept {
                Some(r) if r.status == TestStatus::Passed => {}
                Some(r) if r.status == TestStatus::Failed => refused.push((r.status, r.report)),
                // A pushed commit checked again answers from what was kept.
                Some(r) if tree.kept_only => refused.push((r.status, r.report)),
                _ => to_run.push((p, false)),
            }
        }
        // Who pays for each pack's cases. A pack this version brings (new
        // or changed) is judged for it: its publisher pays, refused before
        // any case runs when they cannot. A carried pack's run is optional
        // work on the clax's own pack: whoever answers for the clax pays
        // (a person who publishes, say, only the page is never charged for
        // it), and when they cannot be charged it is not run at this
        // publish, its result left as it is.
        let mut payers: Vec<(&VersionPack, bool, Payer)> = Vec::new();
        if to_run.iter().any(|(_, carries)| !carries) {
            let payer = match &tree.payer {
                Some(p) => p.clone(),
                None if exists => Payer::Person(self.answerer(&st, tree.artifact)?),
                None => Payer::Person(clax_store::roles::OWNER.to_string()),
            };
            Tests::admit(&st, &payer)?;
            payers.extend(
                to_run
                    .iter()
                    .filter(|(_, carries)| !carries)
                    .map(|(p, _)| (*p, false, payer.clone())),
            );
        }
        if to_run.iter().any(|(_, carries)| *carries) {
            let answerer = self.answerer(&st, tree.artifact)?;
            // On the answerer's own run's publish, charged on its step.
            let payer = match &tree.payer {
                Some(p) if p.person() == answerer => p.clone(),
                _ => Payer::Person(answerer),
            };
            if Tests::can_pay(&st, payer.person())? {
                payers.extend(
                    to_run
                        .iter()
                        .filter(|(_, carries)| *carries)
                        .map(|(p, _)| (*p, true, payer.clone())),
                );
            }
        }
        if !payers.is_empty() {
            let valid = valid().await?;
            for (p, carries, payer) in payers {
                let v = valid.iter().find(|v| v.name == p.name).ok_or_else(|| {
                    CoreError::invalid(
                        "internal",
                        format!("the pack {} passed and could not be read again", p.name),
                    )
                })?;
                // Under the clax's content lock: a case's isolate is taken
                // at once or the case ends undecided, never waited for, so
                // a run waiting on this lock is never waited on here.
                let (results, compute) =
                    clax_bot_sandbox::at_once(self.run_within(v, &valid, started, &payer)).await;
                let (status, report) = report_of(v, &build, &results);
                let (_, kept) =
                    Tests::charge_and_keep(&st, &payer, p, &build, compute, status, &report)?;
                if kept.status != TestStatus::Passed && !carries {
                    refused.push((kept.status, kept.report));
                }
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        refused.sort_by(|a, b| a.1["pack"].as_str().cmp(&b.1["pack"].as_str()));
        Err(refusal(refused))
    }
}

/// What refuses pack `p` of a candidate at its acceptance on `build`,
/// given what its check decided there (`checked`) and the result kept
/// there (`kept`): nothing when either says it passed; else the refusal
/// from the kept report when it agrees with the check, else from the
/// check; and `inconclusive` when neither decided it.
fn accepted_on(
    checked: Option<&clax_core::packs::CasesRun>,
    kept: Option<clax_store::pack_tests::TestResult>,
    p: &VersionPack,
    build: &str,
) -> Option<(TestStatus, Value)> {
    use clax_core::packs::CasesOutcome;
    let status_of = |o: CasesOutcome| match o {
        CasesOutcome::Passed => TestStatus::Passed,
        CasesOutcome::Failed => TestStatus::Failed,
        CasesOutcome::Inconclusive => TestStatus::Inconclusive,
    };
    match (checked, kept) {
        (Some(c), _) if c.outcome == CasesOutcome::Passed => None,
        (Some(c), Some(r)) if r.status == status_of(c.outcome) => Some((r.status, r.report)),
        (Some(c), _) => {
            let cases: Vec<Value> = c
                .failing
                .iter()
                .map(|(name, status)| json!({"name": name, "status": status}))
                .collect();
            Some((
                status_of(c.outcome),
                json!({
                    "pack": p.name, "hash": p.hash, "build": build,
                    "passed": c.passed, "total": c.total, "cases": cases,
                }),
            ))
        }
        (None, Some(r)) if r.status == TestStatus::Passed => None,
        (None, Some(r)) if r.status == TestStatus::Failed => Some((r.status, r.report)),
        (None, _) => Some((
            TestStatus::Inconclusive,
            json!({
                "pack": p.name, "hash": p.hash, "build": build,
                "passed": 0, "total": 0, "cases": [],
                "undecided": "no check of the candidate decided its cases on this build",
            }),
        )),
    }
}

/// A check not run, refusing nothing.
fn skipped() -> clax_store::candidates::CheckResult {
    clax_store::candidates::CheckResult {
        state: clax_store::candidates::CheckState::Skipped,
        passed: None,
        total: None,
        failing: Vec::new(),
        compute: None,
        credits_milli: None,
        charged: None,
    }
}

/// What a pack's kept result says of its cases; `compute` and
/// `credits_milli` what running them now cost (none for a result kept
/// before, which charged nothing).
fn cases_run(
    kept: &clax_store::pack_tests::TestResult,
    compute: i64,
    credits_milli: i64,
) -> clax_core::packs::CasesRun {
    let failing = kept.report["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some((
                c["name"].as_str()?.to_string(),
                c["status"].as_str()?.to_string(),
            ))
        })
        .collect();
    let count = |k: &str| u32::try_from(kept.report[k].as_u64().unwrap_or(0)).unwrap_or(0);
    clax_core::packs::CasesRun {
        outcome: match kept.status {
            TestStatus::Passed => clax_core::packs::CasesOutcome::Passed,
            TestStatus::Failed => clax_core::packs::CasesOutcome::Failed,
            TestStatus::Inconclusive => clax_core::packs::CasesOutcome::Inconclusive,
        },
        passed: count("passed"),
        total: count("total"),
        failing,
        compute,
        credits_milli,
    }
}

/// A check's decision from a pack's kept `status` and `report`, and what
/// its cases cost and whom they charged.
fn check_result(
    status: TestStatus,
    report: &Value,
    cost: Option<(i64, i64, Payer)>,
) -> clax_store::candidates::CheckResult {
    use clax_store::candidates::{CheckState, Failing};
    let count = |k: &str| report[k].as_u64().and_then(|n| u32::try_from(n).ok());
    let failing = report["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Failing {
                name: c["name"].as_str()?.to_string(),
                code: c["status"].as_str()?.to_string(),
            })
        })
        .collect();
    let (compute, credits, charged) = match cost {
        Some((c, k, p)) => (Some(c), Some(k), Some(p)),
        None => (None, None, None),
    };
    clax_store::candidates::CheckResult {
        state: match status {
            TestStatus::Passed => CheckState::Passed,
            TestStatus::Failed => CheckState::Failed,
            TestStatus::Inconclusive => CheckState::Inconclusive,
        },
        passed: count("passed"),
        total: count("total"),
        failing,
        compute,
        credits_milli: credits,
        charged,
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

/// The failed report of `pack`, carried by a version whose files this
/// build's static checks (`report`) no longer let it in from: no case run,
/// and `refused`, the refusals of its files and of `clax.json` (each cut
/// to [`MESSAGE_BYTES`]), or why none names it.
fn statically_refused(pack: &VersionPack, build: &str, report: &clax_pack::Report) -> Value {
    let dir = format!("packs/{}", pack.name);
    let mut refused: Vec<String> = report
        .refusals
        .iter()
        .filter(|r| {
            r.file == "clax.json"
                || r.file
                    .strip_prefix(&dir)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .map(|r| cut(&r.to_string()))
        .collect();
    if refused.is_empty() {
        refused.push(format!(
            "this build of Clax does not read the pack at {} from its files",
            pack.hash
        ));
    }
    json!({
        "pack": pack.name, "hash": pack.hash, "build": build,
        "passed": 0, "total": 0, "cases": [], "refused": refused,
    })
}

/// One pack's report as a sentence: `packs/board: 1 of 2 tests failed
/// (move-to-doing)`, or for one this build's static checks refused,
/// `packs/board: refused by this build's checks (<the first refusal>)`,
/// or for a candidate's pack nothing decided, `packs/board: <why>`.
fn sentence(report: &Value) -> String {
    if let Some(why) = report["undecided"].as_str() {
        return format!("packs/{}: {why}", report["pack"].as_str().unwrap_or(""));
    }
    if let Some(first) = report["refused"].get(0).and_then(Value::as_str) {
        return format!(
            "packs/{}: refused by this build's checks ({first})",
            report["pack"].as_str().unwrap_or("")
        );
    }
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

/// The refusal of a version whose packs' reports are `refused`, the
/// reports fitted to [`DETAIL_BYTES`] (a report past it given as its
/// header and `more`).
fn refusal(refused: Vec<(TestStatus, Value)>) -> CoreError {
    let failed = refused.iter().any(|(s, _)| *s == TestStatus::Failed);
    let message = refused
        .iter()
        .map(|(_, r)| sentence(r))
        .collect::<Vec<_>>()
        .join("; ");
    let message = cut(&message);
    let mut room = Room(DETAIL_BYTES);
    let packs: Vec<Value> = refused
        .into_iter()
        .map(|(_, mut r)| {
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
