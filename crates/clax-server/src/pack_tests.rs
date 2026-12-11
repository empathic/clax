//! The packs' tests, a check of proposed versions (`clax_core::checks`;
//! the Pack API reference, 9.2): a proposal that brings a pack is
//! published only once that pack's cases pass.
//!
//! - **Registered** as `packs` by every native daemon
//!   ([`crate::packs::install`]): its checks are named `packs:<pack>`.
//! - **Due** ([`Check::due`]) on a proposal that lists packs and holds a
//!   file under `packs/`: first the packs are validated
//!   ([`crate::packs::PackCheck`]), and a proposal one of whose packs is
//!   invalid is refused then (`invalid_pack`), before anything of it is
//!   kept; then a check is due for each valid pack whose hash has not
//!   passed on this build, unless the version the proposal is based on
//!   carries the same hash. A pack the clax already carries is never
//!   judged again at a publish: failed or undecided on this build, no new
//!   run binds it ([`Tests::bindable`]), and the clax still takes
//!   versions. A proposal with nothing due is published at once.
//! - **Run** ([`Check::run`]): a hash whose result on this build is kept
//!   decided answers from it, running nothing (the same files on the same
//!   build give the same outcome); otherwise its library tests run through
//!   [`clax_pack_run::run_cases_metered`], each on a scratch store of its
//!   own, in the sandbox ClaxBot's scripts run in ([`crate::bot::sandbox`])
//!   under its default limits, one at a time while the suite's budget
//!   lasts ([`Tests::budget`], from when the proposal was made); a case
//!   not started by then is undecided. The checks run outside the
//!   artifact's content lock, on the runtime's blocking pool when called
//!   off one.
//! - **Decided** as the pack's cases are: `failed` when one failed,
//!   `inconclusive` when none failed and one could not be decided,
//!   `passed` otherwise (a pack with no library test passes). The
//!   proposal is refused `check_failed` or `check_inconclusive`, naming
//!   `packs:<pack>`, as for any check. The check's detail
//!   ([`summary`]) names the pack, its hash, the build, the counts and the
//!   names of the cases that did not pass, and nothing of a case's values,
//!   documents or logs (a check's detail holds no document values,
//!   `clax_core::checks`); the whole report is kept with the result.
//! - **Kept.** Each pack's result is kept by its hash, its Pack API
//!   version and the build ([`clax_pack_run::build_key`],
//!   [`PackTests::build`]) in `pack_test_results` (`clax_store::pack_tests`);
//!   a decided one is never replaced, an inconclusive one is by the next
//!   run.
//! - **Charged.** Test compute is metered like any other: a pack's cases'
//!   compute (`clax_pack_run::LibraryUsage::compute`, CPU at the service's
//!   memory) is the check's cost on the pack's tests line
//!   (`clax_store::credits::tests_line`, `tests.compute.<pack>`), charged
//!   by the proposal system to the person the proposal is for. A kept
//!   result runs nothing, and costs nothing.
//! - **Only a passed hash binds.** A hash binds into a new run only once
//!   its tests passed on this build ([`Tests::bindable`]). A version that
//!   was no proposal (a creation, a fork, a pushed commit), and every
//!   current version after a new build, holds hashes with no result there:
//!   the first request that finds one starts its suite in the background,
//!   once, paid by whoever answers for the clax (on a hosted Clax its
//!   maker, on a person's own the owner), and only when they can be
//!   charged now.
//! - **Run for the payer.** A suite's cases run for the person it is
//!   charged to (the proposal's, or whoever answers for the clax), whose
//!   share of a bounded sandbox's isolates (the hosted Worker's) they draw
//!   on ([`clax_pack_run::run_cases_metered`]'s `person`,
//!   `clax_bot_sandbox::Sandbox::serve_for`); natively nothing bounds it.

use chrono::{DateTime, Utc};
use clax_bot_sandbox::Sandbox;
use clax_core::ArtifactId;
use clax_core::checks::{Check, Cost, Decided, Due, Outcome as CheckOutcome, Proposal, Started};
use clax_core::manifest::MANIFEST_PATH;
use clax_core::packs::{Bindable, CHECK_REGISTRANT, Payer, TreeRead, VersionPack, is_pack_path};
use clax_core::working::Clock;
use clax_core::{CoreError, Result};
use clax_pack::{Observed, Status, ValidPack, Verdict};
use clax_pack_run::{MESSAGE_BYTES, build_key, cut};
use clax_store::Store;
use clax_store::pack_tests::TestStatus;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// How many test results no version carries on this build are kept
/// (`clax_store::Store::keep_pack_test_result`'s `keep_others`): a refused
/// proposal's failed result, answered from at its next proposal, and an
/// undecided one. No existing bound governs how many such rows are kept;
/// this one keeps the table from growing with every refused pack.
pub const KEPT_UNCARRIED: usize = 32;

/// The most bytes of JSON a pack's kept report takes: 64 KiB. A pack's
/// cases are not counted by any bound (each value, message and log line
/// is cut to [`MESSAGE_BYTES`], but a pack may hold any number of cases).
pub const DETAIL_BYTES: usize = 64 * 1024;

/// The most case names a check's detail lists of those that did not pass
/// ([`summary`]); the rest are counted in `more`.
pub const SUMMARY_NAMES: usize = 32;

/// The build a daemon keeps its packs' test results under:
/// [`clax_pack_run::build_key`] of [`crate::bot::sandbox_engine`].
#[must_use]
pub fn daemon_build() -> String {
    build_key(crate::bot::sandbox_engine())
}

/// The build `st`'s installed check keeps and reads its packs' test
/// results under (`Store::pack_tests_build`), or [`daemon_build`] when the
/// check runs no tests.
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

    /// The library tests of `pack` named in `names`, run and judged, with
    /// the compute they used in script compute's base (MiB·ms,
    /// `clax_pack_run::LibraryUsage::compute`): what the suite is charged.
    /// `packs` are the version's valid packs, those `pack` depends on
    /// among them (reference 8.10). A runner that measures nothing answers
    /// 0. The cases run for `person`, by their person key (`None`: no
    /// one): the person the suite is charged to, whose share of a bounded
    /// sandbox's isolates they draw on.
    async fn run(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        names: &[String],
        person: Option<&str>,
    ) -> (CaseResults, i64);
}

/// The sandbox [`SandboxTests`] runs the cases in, `Send + Sync` as
/// [`PackTests`] is: the sandbox itself natively; on a Worker, whose
/// sandbox holds JavaScript values, in a `SendWrapper`.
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

/// The cases of a pack in a sandbox ([`clax_pack_run::run_cases_metered`]).
pub struct SandboxTests {
    sandbox: SharedSandbox,
    build: String,
    /// [`PackTests::case_wall`] of `sandbox`.
    case_wall: Duration,
    /// The runtime the cases run on when the check is called off one.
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
            runtime: clax_rt::Handle::try_current().ok(),
        }
    }

    /// The same, a case's longest busy time `wall` (its sandbox's
    /// watchdog), for a sandbox that is not [`crate::bot::sandbox`].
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
#[must_use]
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

    async fn run(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        names: &[String],
        person: Option<&str>,
    ) -> (CaseResults, i64) {
        let (sandbox, owned, picked) = (self.sandbox.clone(), pack.clone(), names.to_vec());
        let (deps, person) = (packs.to_vec(), person.map(str::to_string));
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

/// The packs' tests as a check of proposed versions (see the [module
/// docs](self)).
#[derive(Clone)]
pub struct Tests {
    runner: Arc<dyn PackTests>,
    /// The store the results are kept in, which holds the check: weak, so
    /// neither keeps the other.
    store: Weak<Store>,
    /// The static checks, which read a proposal's packs.
    packs: Arc<crate::packs::PackCheck>,
    /// The clock the suite's budget is measured on.
    clock: Arc<dyn Clock>,
    /// The publish's own deadline (`AppState::publish_timeout`).
    publish_timeout: Duration,
    /// The runtime a suite decided in the background runs on: the one the
    /// tests were made on.
    runtime: Option<clax_rt::Handle>,
    /// The `(hash, build)` whose suite is being decided in the background:
    /// one suite at a time for each; one that could not be decided stays.
    deciding: Arc<Mutex<HashSet<(String, String)>>>,
    /// Whether the daemon is hosted: who answers for a clax, and so pays
    /// for a suite no proposal made, is then its maker ([`Tests::answerer`]).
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
            packs: Arc::new(crate::packs::PackCheck::for_daemon()),
            clock,
            publish_timeout,
            runtime: clax_rt::Handle::try_current().ok(),
            deciding: Arc::new(Mutex::new(HashSet::new())),
            hosted: false,
        }
    }

    /// These tests, on a hosted daemon when `hosted` ([`Tests::answerer`]).
    #[must_use]
    pub fn hosted(self, hosted: bool) -> Tests {
        Tests { hosted, ..self }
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

    /// The build these tests keep their results under.
    #[must_use]
    pub fn build(&self) -> String {
        self.runner.build()
    }

    fn store(&self) -> Result<Arc<Store>> {
        self.store.upgrade().ok_or(CoreError::TaskFailed)
    }

    /// Who answers for clax `id`, and so pays for a suite no proposal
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

    /// Whether `person` can be charged for a suite now: their week's
    /// credits are not used up, or their usage is unenforced.
    ///
    /// # Errors
    /// The store's.
    fn can_pay(st: &Store, person: &str) -> Result<bool> {
        Ok(st.flags_of(person)?.claxbot_unenforced || !st.week_usage_now(person)?.exhausted)
    }

    /// How long a suite may take: the publish's deadline less the longest
    /// one library test may take, run [`clax_pack_run::ATTEMPTS`] times
    /// (each to the sandbox's watchdog, [`PackTests::case_wall`]), so the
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
    /// With the compute they used. Run for `person` ([`PackTests::run`]).
    async fn run_within(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        started: DateTime<Utc>,
        person: Option<&str>,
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
                .run(pack, packs, std::slice::from_ref(name), person)
                .await;
            out.extend(ran);
            compute = compute.saturating_add(used);
        }
        (out, compute)
    }

    /// Runs `pack`'s suite (its dependencies among `valid`) from
    /// `started` for `person` (who pays for it), and keeps its result on
    /// this build: the result kept, and the compute the run used.
    async fn run_and_keep(
        &self,
        st: &Store,
        pack: &ValidPack,
        valid: &[ValidPack],
        started: DateTime<Utc>,
        person: Option<&str>,
    ) -> Result<(clax_store::pack_tests::TestResult, i64)> {
        let build = self.runner.build();
        let (results, compute) = self.run_within(pack, valid, started, person).await;
        let (status, report) = report_of(pack, &build, &results);
        let kept = st.keep_pack_test_result(
            &pack.hash.to_string(),
            &pack.manifest.version.to_string(),
            &build,
            status,
            &report,
            KEPT_UNCARRIED,
        )?;
        Ok((kept, compute))
    }

    /// Whether `pack`, at version `n` of `id`, may bind into a new run on
    /// this build (`VersionCheck::bindable`): only when its result here is
    /// `passed`. `failed` is [`Bindable::Failed`], and `inconclusive`
    /// [`Bindable::Inconclusive`]: neither is run again by a request. With
    /// no result on this build it is [`Bindable::Undecided`], and its
    /// suite is decided in the background, once for each hash and build
    /// however many requests ask: its files read from version `n`, run
    /// under the same budget as a proposal's, kept as a proposal's check
    /// keeps it; a pack this build's static checks no longer let in from
    /// those files is kept `failed`, its report the refusals. A suite
    /// whose answerer cannot be charged is not started and leaves nothing
    /// behind: the next request that finds no result tries again. A suite
    /// that could not be decided (the store's error) is not started again
    /// until the process is.
    ///
    /// # Errors
    /// The store's.
    pub fn bindable(&self, id: &ArtifactId, n: u32, pack: &VersionPack) -> Result<Bindable> {
        let st = self.store()?;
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
            .unwrap_or_else(|e| e.into_inner())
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
        let deciding = || self.deciding.lock().unwrap_or_else(|e| e.into_inner());
        if !deciding().insert(key.clone()) {
            return Ok(());
        }
        // A suite keeps its result before it leaves `deciding`: read again
        // once the key is held, a suite that ended since the caller's read
        // is not started again.
        let kept = st.pack_test_result(&pack.hash, &pack.clax_pack, &build);
        if !matches!(kept, Ok(None)) {
            deciding().remove(&key);
            return kept.map(|_| ());
        }
        // An answerer who cannot be charged starts nothing and leaves no
        // mark, so a later request asks again.
        let payable = self
            .answerer(st, id)
            .and_then(|who| Tests::can_pay(st, &who));
        if !matches!(payable, Ok(true)) {
            deciding().remove(&key);
            return payable.map(|_| ());
        }
        let (me, id, pack) = (self.clone(), id.clone(), pack.clone());
        rt.spawn(async move {
            match me.decide(&id, n, &pack, &build).await {
                // Decided, or not charged after all (the answerer's credits
                // ran out since): either way no longer being decided.
                Ok(_) => {
                    me.deciding
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&key);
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
    /// version `n` of `id`, charged to whoever answers for the clax:
    /// whether it was decided, `false` when they could not be charged,
    /// nothing run or kept.
    async fn decide(
        &self,
        id: &ArtifactId,
        n: u32,
        pack: &VersionPack,
        build: &str,
    ) -> Result<bool> {
        let st = self.store()?;
        let checked = crate::packs::check_version(&st, id, n).await?;
        let report = &checked.0;
        match report
            .valid
            .iter()
            .find(|v| v.name == pack.name && v.hash.to_string() == pack.hash)
        {
            Some(v) => {
                let payer = Payer::Person(self.answerer(&st, id)?);
                if !Tests::can_pay(&st, payer.person())? {
                    return Ok(false);
                }
                let (_, compute) = self
                    .run_and_keep(
                        &st,
                        v,
                        &report.valid,
                        self.clock.now(),
                        Some(payer.person()),
                    )
                    .await?;
                if compute > 0 {
                    let ks = st.key_source_of(payer.person())?;
                    let usage = clax_store::credits::Metered::new(
                        clax_store::credits::tests_line(&pack.name),
                        compute,
                        ks,
                    );
                    st.charge_pack_tests(&payer, &[usage])?;
                }
            }
            // This build's static checks no longer let the pack in: decided
            // failed, from those checks, so it binds nothing until it is
            // fixed and published again.
            None => {
                st.keep_pack_test_result(
                    &pack.hash,
                    &pack.clax_pack,
                    build,
                    TestStatus::Failed,
                    &statically_refused(pack, build, report),
                    KEPT_UNCARRIED,
                )?;
            }
        }
        Ok(true)
    }

    /// The packs a proposal carries, valid, as the static checks read
    /// them; `None` when it lists none or holds no file under `packs/`.
    async fn proposal_packs(&self, proposal: &Proposal<'_>) -> Result<Option<clax_pack::Report>> {
        if !proposal.files.contains_key(MANIFEST_PATH)
            || !proposal.files.keys().any(|p| is_pack_path(p))
        {
            return Ok(None);
        }
        let reader = ProposalFiles(proposal);
        let Some(manifest) = reader.read(MANIFEST_PATH).await? else {
            return Ok(None);
        };
        if clax_core::packs::listed(&manifest).is_none() {
            return Ok(None);
        }
        let (report, _) = self.packs.validate(proposal.files, &reader).await?;
        Ok(Some(report))
    }
}

/// A proposal's files, as a [`TreeRead`].
struct ProposalFiles<'a, 'b>(&'a Proposal<'b>);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for ProposalFiles<'_, '_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        if !self.0.files.contains_key(path) {
            return Ok(None);
        }
        self.0.reader.read(path).await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Check for Tests {
    fn registrant(&self) -> &str {
        CHECK_REGISTRANT
    }

    async fn due(&self, proposal: &Proposal<'_>) -> Result<Vec<Due>> {
        let Some(report) = self.proposal_packs(proposal).await? else {
            return Ok(Vec::new());
        };
        let st = self.store()?;
        let build = self.runner.build();
        // A pack the version it is based on carries at the same hash was
        // let in by an earlier version: never judged again here.
        let carried: HashSet<String> = if proposal.base > 0 {
            st.version_packs(proposal.artifact, proposal.base)?
                .into_iter()
                .map(|p| p.hash)
                .collect()
        } else {
            HashSet::new()
        };
        let mut due = Vec::new();
        for v in &report.valid {
            let (hash, clax_pack) = (v.hash.to_string(), v.manifest.version.to_string());
            if carried.contains(&hash) {
                continue;
            }
            let kept = st.pack_test_result(&hash, &clax_pack, &build)?;
            if kept.is_some_and(|r| r.status == TestStatus::Passed) {
                continue;
            }
            due.push(Due {
                what: v.name.clone(),
                detail: json!({"pack": v.name, "hash": hash, "clax_pack": clax_pack, "build": build}),
            });
        }
        Ok(due)
    }

    async fn run(
        &self,
        proposal: &Proposal<'_>,
        what: &str,
        detail: &Value,
        started: Started,
    ) -> Result<Decided> {
        let st = self.store()?;
        let build = self.runner.build();
        let (hash, clax_pack) = (
            detail["hash"].as_str().unwrap_or_default(),
            detail["clax_pack"].as_str().unwrap_or_default(),
        );
        // A decided result answers, running nothing.
        if let Some(kept) = st.pack_test_result(hash, clax_pack, &build)?
            && kept.status != TestStatus::Inconclusive
        {
            return Ok(decided(&kept, Vec::new()));
        }
        let report = self.proposal_packs(proposal).await?.ok_or_else(|| {
            CoreError::invalid(
                "internal",
                format!("the proposal no longer lists the pack {what}"),
            )
        })?;
        let v = report
            .valid
            .iter()
            .find(|v| v.name == what && v.hash.to_string() == hash)
            .ok_or_else(|| {
                CoreError::invalid(
                    "internal",
                    format!("the pack {what} passed and could not be read again at {hash}"),
                )
            })?;
        let (kept, compute) = self
            .run_and_keep(&st, v, &report.valid, started, proposal.person)
            .await?;
        let cost = if compute > 0 {
            vec![Cost {
                line: clax_store::credits::tests_line(what),
                qty: compute,
            }]
        } else {
            Vec::new()
        };
        Ok(decided(&kept, cost))
    }
}

/// The check's decision on a pack whose result is `kept`, costing `cost`.
fn decided(kept: &clax_store::pack_tests::TestResult, cost: Vec<Cost>) -> Decided {
    Decided {
        outcome: match kept.status {
            TestStatus::Passed => CheckOutcome::Passed,
            TestStatus::Failed => CheckOutcome::Failed,
            TestStatus::Inconclusive => CheckOutcome::Inconclusive,
        },
        detail: summary(&kept.report),
        cost,
    }
}

/// A check's detail of a pack's `report` ([`report_of`]): its pack, hash,
/// build and counts, and the names of the cases that failed and that
/// could not be decided (at most [`SUMMARY_NAMES`] in all, the rest
/// counted in `more`); for a pack this build's static checks refused, the
/// first refusal. Nothing of a case's values, documents or logs.
#[must_use]
pub fn summary(report: &Value) -> Value {
    let mut out = json!({
        "pack": report["pack"], "hash": report["hash"], "build": report["build"],
        "passed": report["passed"], "total": report["total"],
    });
    let mut listed = 0usize;
    let mut more = report["more"].as_u64().unwrap_or(0);
    for status in ["failed", "inconclusive"] {
        let mut names = Vec::new();
        for c in report["cases"].as_array().into_iter().flatten() {
            if c["status"] != status {
                continue;
            }
            if listed < SUMMARY_NAMES {
                names.push(c["name"].clone());
                listed += 1;
            } else {
                more += 1;
            }
        }
        out[status] = Value::Array(names);
    }
    if more > 0 {
        out["more"] = json!(more);
    }
    if let Some(first) = report["refused"].get(0) {
        out["refused"] = first.clone();
    }
    out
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

/// One case that did not pass, as a report keeps it, within `room`;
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
            clax_pack::Outcome::Result(r) => json!({"result": cut_value(r)}),
            clax_pack::Outcome::Error(code) => json!({"error": code}),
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

/// A pack's status on `results`, and its report: failed when a case
/// failed, else inconclusive when one could not be decided, else passed.
/// The report is `{pack, hash, build, passed, total, cases, more?}`, each
/// case that did not pass `{name, test, status, why?, expected, got,
/// documents: {missing, unexpected, differ: [{path, expected, got}]},
/// logs, cut?}`, within [`DETAIL_BYTES`].
#[must_use]
pub fn report_of(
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

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
