//! Running a pack's evals (the Pack API reference, 7.7; the packs design,
//! section 5, "Cases: tests and evals"): what a start makes, how each
//! trial's run is observed and judged when it ends, and an eval's state
//! as the routes show it ([`crate::routes::pack_evals`]).
//!
//! # A start
//!
//! An eval runs the eval cases of one pack of one clax at the pack's hash
//! in force, read from the version that carried it (its cases are part of
//! the hash). For each case in name order, each of its tiers in its order
//! (those the start names, when it names some), each trial from 1, one
//! trial: a run of the case's agent, resolved at that hash as a start of
//! the agent is ([`crate::agent_runs::resolve_agent`]), on the tier's
//! model, under the agent's limits, paid for by whoever started the eval
//! as any run of theirs is (`admit_run`: their credits, their key or the
//! instance's). What a start will make is said before anything is made
//! ([`Plan`]): the runs, and the most credits they may spend (each run's
//! `max_run_credits`).
//!
//! Every trial is made at the start, in one transaction with the eval
//! (`clax_store::Store::create_eval`), each run queued in the driver's
//! eval lane (`started_by` `eval:<eval ID>`). Before it, each trial's
//! scratch store is made and seeded from its case's fixture, a file of its
//! own under the home ([`scratch_path`]); a start that fails removes them.
//!
//! # What a trial reaches
//!
//! Its run has no artifact. Its one pack binding pins the hash, and names
//! the trial (`clax_bot::library::Fixture`): its library's documents are
//! the scratch store alone (`crate::bot::library`), its page operations
//! are answered by the case's script (`clax_bot::scripted_page`), and it
//! holds nothing of Clax's own (no `clax` binding: no draft, file,
//! thread, document or long-lived state of the clax). The pack's approval
//! at the pinned hash is checked on every call, so withdrawing it makes
//! the next call `forbidden`. No listing of the clax's runs shows it, and
//! nothing it writes is announced to the clax's viewers.
//!
//! # Judging
//!
//! A trial is judged once its run has ended ([`settle`]): its end
//! (finished; unfinished, for a reason of the agent's; or inconclusive,
//! for credits, a stop the agent did not make or a run that could not
//! go on), its result, its scratch store as it is then, the operations of
//! its calls in order, its committed steps, and its credits. Judging is
//! pure (`clax_pack::judge_eval`) and kept once
//! (`clax_store::Store::keep_trial`): a crash before it is kept leaves the
//! trial unjudged, to be judged when the eval is next settled, from the
//! run's row and the store, never from memory. A trial whose run or store
//! cannot be read is inconclusive, never passed.
//!
//! An eval is settled when a trial's run ends (the run's events, followed
//! by [`follow`]), when its state is read, and when a daemon starts
//! ([`follow_running`]), until every trial is judged, a cancelled eval's
//! too. Once every trial is judged a running eval is `ended`, and the
//! scratch stores are removed. Deleting the clax stops its evals' runs
//! (`clax_store::Store::delete_artifact`) and its evals go; their scratch
//! stores are removed by their followers, or by the sweep of a daemon that
//! starts.

use crate::agent_runs::{ResolvedAgent, StartRefusal, resolve_agent};
use clax_bot::library::Fixture;
use clax_core::config::ModelTier;
use clax_core::{ArtifactId, CoreError, Home};
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_pack::{EvalCase, EvalObserved, Status, TrialVerdict as Judged};
use clax_store::Store;
use clax_store::bot_runs::{EVAL_STARTED_BY, NewEvalRun, Run, RunStatus, StepKind};
use clax_store::credits::KeySource;
use clax_store::pack_evals::{Eval, EvalStatus, NewEval, NewTrial, Trial, TrialVerdict};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// How many evals of a pack are kept, beside those running: as many as
/// the daemon keeps of packs' checked files ([`crate::packs::cached`]),
/// which bounds the pack tests' kept results too.
#[must_use]
pub fn kept_evals() -> usize {
    crate::packs::cached()
}

/// The longest a read of an eval's state waits for its next trial to
/// end (`wait_ms`): as long as a page's `serve` is held
/// ([`clax_bot::bot_surfaces::HubLimits::serve_wait_ms`]), the daemon's
/// other long poll of a run's progress.
#[must_use]
pub fn max_wait_ms(s: &AppState) -> u64 {
    s.bot_surfaces.limits().serve_wait_ms
}

/// The directory of eval `id`'s scratch stores.
fn eval_dir(home: &Home, id: &str) -> PathBuf {
    home.root().join("evals").join(id)
}

/// The file of the scratch store of the trial `trial`
/// (`<eval ID>/<ordinal>`): `<home>/evals/<eval ID>/<ordinal>.sqlite`;
/// `None` for a trial that is not well formed (`Fixture::parts`), which
/// names no file.
#[must_use]
pub fn scratch_path(home: &Home, trial: &str) -> Option<PathBuf> {
    let (eval, n) = Fixture::parts(trial)?;
    Some(eval_dir(home, eval).join(format!("{n}.sqlite")))
}

/// Removes eval `id`'s scratch stores, on a blocking thread; one already
/// gone is no error.
async fn remove_stores(home: &Home, id: &str) {
    let (dir, id) = (eval_dir(home, id), id.to_string());
    let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
    match removed {
        Ok(Ok(())) => {}
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(Err(e)) => tracing::warn!("clax-server: the scratch stores of eval {id} stay: {e}"),
        Err(e) => tracing::warn!("clax-server: the scratch stores of eval {id} stay: {e}"),
    }
}

/// What a start asks for: the cases (all the pack's evals when none), the
/// tiers among each case's (all of them when none), the trials at each
/// tier (each case's own when none); and, for a start that is not a dry
/// run, the plan its starter was told (`hash`, `max_credits`), which must
/// be the plan it makes ([`Plan::told`]).
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    #[serde(default)]
    pub cases: Option<Vec<String>>,
    #[serde(default)]
    pub tiers: Option<Vec<String>>,
    #[serde(default)]
    pub trials: Option<u32>,
    /// Say what the start would make, and make nothing.
    #[serde(default)]
    pub dry_run: bool,
    /// The plan's `hash` its starter was told.
    #[serde(default)]
    pub hash: Option<String>,
    /// The plan's `max_credits` its starter was told.
    #[serde(default)]
    pub max_credits: Option<u64>,
}

/// One case as a start runs it.
struct Planned {
    name: String,
    case: EvalCase,
    resolved: ResolvedAgent,
    /// Each tier with its model and the key its runs use.
    tiers: Vec<(ModelTier, String, KeySource)>,
    trials: u32,
    /// Of `trials`, how many must pass at a tier: the case's, at most
    /// `trials`.
    pass: u32,
    /// The most credits one of its runs may spend: the instance's
    /// `max_run_credits`, within the agent's own when it gives one.
    per_run: u64,
}

/// What a start makes, said before anything is.
pub struct Plan {
    pub pack: String,
    pub hash: String,
    pub version: u32,
    pub build: String,
    cases: Vec<Planned>,
    /// The person the runs act for and are paid by.
    person: String,
}

impl Plan {
    /// The most credits the start's runs may spend: each case's runs at
    /// its own runs' bound.
    #[must_use]
    pub fn max_credits(&self) -> u64 {
        self.cases
            .iter()
            .map(|c| {
                let runs = (c.tiers.len() as u64).saturating_mul(u64::from(c.trials));
                runs.saturating_mul(c.per_run)
            })
            .fold(0, u64::saturating_add)
    }

    /// Whether `ask`, a start, names this plan as its starter was told it
    /// by a dry run: 400 `invalid_request` for a start that names no
    /// `hash` or `max_credits`, 409 `plan_changed` when either differs
    /// from this plan's.
    ///
    /// # Errors
    /// As above.
    pub fn told(&self, ask: &Ask) -> Result<(), ApiError> {
        let (Some(hash), Some(max_credits)) = (&ask.hash, ask.max_credits) else {
            return Err(bad(
                "invalid_request",
                "a start names the `hash` and `max_credits` of the plan its dry run said",
            ));
        };
        let mut changed = Vec::new();
        if *hash != self.hash {
            changed.push(format!(
                "the pack's hash in force is now {}, not {}",
                self.hash,
                hash.escape_debug()
            ));
        }
        if max_credits != self.max_credits() {
            changed.push(format!(
                "its runs may now spend at most {} credits, not {max_credits}",
                self.max_credits()
            ));
        }
        if !changed.is_empty() {
            return Err(conflict(
                "plan_changed",
                format!(
                    "the plan changed since its dry run: {}; ask for it again with a dry run",
                    changed.join(", and ")
                ),
            ));
        }
        Ok(())
    }

    /// How many runs the start makes.
    #[must_use]
    pub fn runs(&self) -> usize {
        self.cases
            .iter()
            .map(|c| c.tiers.len() * c.trials as usize)
            .sum()
    }

    /// `{pack, hash, build, cases: [{name, agent, tiers, trials, pass}],
    /// runs, max_credits}`.
    #[must_use]
    pub fn view(&self) -> Value {
        let runs = self.runs();
        json!({
            "pack": self.pack,
            "hash": self.hash,
            "build": self.build,
            "cases": self.cases.iter().map(|c| json!({
                "name": c.name,
                "agent": c.case.agent,
                "tiers": c.tiers.iter().map(|(t, _, _)| t.as_str()).collect::<Vec<_>>(),
                "trials": c.trials,
                "pass": c.pass,
            })).collect::<Vec<_>>(),
            "runs": runs,
            "max_credits": self.max_credits(),
        })
    }
}

fn bad(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::bad_request(code, message.into())
}

fn conflict(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::new(axum::http::StatusCode::CONFLICT, code, message)
}

fn refused(r: StartRefusal) -> ApiError {
    match r {
        StartRefusal::Refused(r) => ApiError::bad_request(r.code.as_str(), r.message),
        // A variant resolved at a version is stale; an eval's agent is a
        // pack's, resolved with none (`plan`), so none is: were one, it is
        // this daemon's fault, not the start's.
        StartRefusal::Stale { path, .. } => ApiError::from(CoreError::InvalidContext(format!(
            "an eval's agent {path} resolved as a variant at a version"
        ))),
        StartRefusal::Store(e) => e.into(),
    }
}

/// The build an eval runs on: the pack tests' (`clax_pack_run::build_key`).
fn build() -> String {
    clax_pack_run::build_key(crate::bot::sandbox_engine())
}

/// The eval cases of pack `name` at `hash`, read from version `version`
/// of `aid`, by name; `None` when the version carries no such pack at that
/// hash. Read once for each version and pack among the last few.
async fn cases_at(
    st: &Store,
    aid: &ArtifactId,
    version: u32,
    name: &str,
    hash: &str,
) -> clax_core::Result<Option<Arc<BTreeMap<String, EvalCase>>>> {
    type Cache = VecDeque<(String, Option<Arc<BTreeMap<String, EvalCase>>>)>;
    static CASES: std::sync::LazyLock<Mutex<Cache>> =
        std::sync::LazyLock::new(|| Mutex::new(VecDeque::new()));
    let key = format!("{}:{version}:{name}:{hash}", aid.as_str());
    if let Some((_, hit)) = CASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(k, _)| *k == key)
    {
        return Ok(hit.clone());
    }
    let (report, _) = crate::packs::check_version(st, aid, version).await?;
    let found = report
        .valid
        .iter()
        .find(|p| p.name == name && p.hash.to_string() == hash)
        .map(|p| {
            Arc::new(
                p.cases
                    .iter()
                    .filter_map(|(n, c)| Some((n.clone(), c.eval()?.clone())))
                    .collect::<BTreeMap<_, _>>(),
            )
        });
    let mut kept = CASES.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(k, _)| *k != key);
    if kept.len() == crate::packs::cached() {
        kept.pop_front();
    }
    kept.push_back((key, found.clone()));
    Ok(found)
}

/// What a start of evals of pack `name` on `aid` by `person` would make
/// ([`Plan`]), checked as the start is: 409 `not_in_force` for a pack
/// with no hash in force, saying why as a start of its agents does
/// (`crate::agent_runs::not_in_force`); 400 `unknown_case` for a case that is no eval of
/// it, `no_evals` for none to run; 400 `invalid_settings` for a tier the
/// start asks for, or one of a case it runs at, that this Clax has no
/// model for (naming those it has), `invalid_request` for no trial; the
/// resolver's refusals (`unknown_agent`, `invalid_settings`); the refusals
/// of a run's start (`no_flag`, `credits_exhausted`, `not_configured`,
/// `model_not_priced`); 429 `too_many_runs` for more runs than a person
/// may have live (the hub's `runs_per_registration`).
///
/// # Errors
/// As above.
pub async fn plan(
    s: &AppState,
    aid: &ArtifactId,
    name: &str,
    person: &str,
    ask: &Ask,
) -> Result<Plan, ApiError> {
    let (id, pack) = (aid.clone(), name.to_string());
    let (bound, settings) = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            // Why it has no hash in force, as a start of its agents says.
            let bound = match crate::agent_runs::bindable_pack(st, &id, &pack)? {
                Some(bound) => Ok(bound),
                None => Err(crate::agent_runs::not_in_force(st, &id, &pack)?),
            };
            Ok((bound, clax_bot::RunSettings::from_store(st)?))
        })
        .await?;
    // Whether it binds on this build is the agent's start's to answer
    // (`resolve_agent`, below): a hash that failed its tests is refused
    // there, as any start of its agents is.
    let (bound, _binds) = bound.map_err(|why| conflict("not_in_force", why))?;
    let (id, pack, hash, version) = (
        aid.clone(),
        name.to_string(),
        bound.hash.clone(),
        bound.version,
    );
    let cases = s
        .store_call_async(move |st| async move { cases_at(&st, &id, version, &pack, &hash).await })
        .await?
        .ok_or_else(|| {
            conflict(
                "not_in_force",
                format!("the version that carried the pack `{name}` in force no longer reads"),
            )
        })?;
    let chosen: Vec<(String, EvalCase)> = match &ask.cases {
        Some(names) => names
            .iter()
            .map(|n| {
                cases.get(n).map(|c| (n.clone(), c.clone())).ok_or_else(|| {
                    bad(
                        "unknown_case",
                        format!(
                            "`{}` is no eval of the pack {name}; its evals: {}",
                            clax_surface::json::quoted(n),
                            cases.keys().cloned().collect::<Vec<_>>().join(", ")
                        ),
                    )
                })
            })
            .collect::<Result<_, _>>()?,
        None => cases.iter().map(|(n, c)| (n.clone(), c.clone())).collect(),
    };
    // The tiers this Clax has a model for: a tier that is none of them is
    // refused only where it would run, one the start asks for or one of a
    // case it runs at.
    let has = crate::agent_runs::environment(&settings).tiers;
    let tier_here = |who: &str, t: &str| {
        ModelTier::parse(t)
            .filter(|tier| has.contains(tier))
            .ok_or_else(|| {
                bad(
                    clax_surface::wire::CODE_INVALID_SETTINGS,
                    format!(
                        "{who}this Clax has no model tier `{}`; it has {}",
                        clax_surface::json::quoted(t),
                        if has.is_empty() {
                            "none".to_string()
                        } else {
                            has.iter()
                                .map(|t| t.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ),
                )
            })
    };
    let only: Option<Vec<ModelTier>> = match &ask.tiers {
        None => None,
        Some(ts) => Some(
            ts.iter()
                .map(|t| tier_here("", t))
                .collect::<Result<_, _>>()?,
        ),
    };
    if ask.trials == Some(0) {
        return Err(bad("invalid_request", "an eval runs at least one trial"));
    }
    let owner = clax_core::db::Caller::new(clax_core::db::Level::Owner, None);
    let mut planned = Vec::new();
    for (case_name, case) in chosen {
        let resolved = resolve_agent(s, aid, &case.agent, None, &owner)
            .await
            .map_err(refused)?;
        if resolved.pack.hash != bound.hash {
            return Err(conflict(
                "not_in_force",
                "the pack's hash in force changed while the eval started: start it again",
            ));
        }
        let mut tiers = Vec::new();
        for t in &case.tiers {
            let asked = only
                .as_ref()
                .is_none_or(|o| o.iter().any(|tier| tier.as_str() == t.as_str()));
            if asked {
                tiers.push(tier_here(&format!("{case_name}: "), t)?);
            }
        }
        if tiers.is_empty() {
            continue;
        }
        let trials = ask.trials.unwrap_or(case.trials);
        planned.push((case_name, case.clone(), resolved, tiers, trials));
    }
    if planned.is_empty() {
        return Err(bad(
            "no_evals",
            format!("the pack {name} has no eval to run at the tiers asked"),
        ));
    }
    // Each tier's model, and whether the person may start a run on it now.
    let (person2, aid2, bot) = (person.to_string(), aid.clone(), s.bot.clone());
    let wanted: Vec<ModelTier> = planned
        .iter()
        .flat_map(|(_, _, _, t, _)| t.clone())
        .collect();
    let admitted: BTreeMap<&'static str, (String, KeySource)> = s
        .store_call(move |st| {
            let mut out = BTreeMap::new();
            for t in wanted {
                if out.contains_key(t.as_str()) {
                    continue;
                }
                let (key, model) = crate::routes::bot::admit_run(
                    st,
                    &bot,
                    &clax_core::audit::AuditCtx::DAEMON,
                    &person2,
                    Some(aid2.as_str()),
                    t,
                )?;
                out.insert(t.as_str(), (model, key));
            }
            Ok(out)
        })
        .await?;
    let cases = planned
        .into_iter()
        .map(|(name, case, resolved, tiers, trials)| {
            let per_run = resolved
                .limits
                .max_run_credits
                .map_or(settings.max_run_credits, |n| {
                    settings.max_run_credits.min(u64::from(n))
                });
            let pass = case.pass.min(trials);
            Planned {
                tiers: tiers
                    .into_iter()
                    .map(|t| {
                        let (model, key) = admitted[t.as_str()].clone();
                        (t, model, key)
                    })
                    .collect(),
                name,
                case,
                resolved,
                trials,
                pass,
                per_run,
            }
        })
        .collect();
    let plan = Plan {
        pack: name.to_string(),
        hash: bound.hash,
        version: bound.version,
        build: build(),
        cases,
        person: person.to_string(),
    };
    // More runs than a person may have live is refused before anything is
    // made, a dry run too; the start's transaction checks the bound again
    // with the person's live runs (`clax_store::Store::create_eval`).
    let max_live = s.bot_surfaces.limits().runs_per_registration;
    if plan.runs() > max_live {
        return Err(ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            clax_store::bot_runs::CODE_TOO_MANY_RUNS,
            format!(
                "this eval makes {} runs and at most {max_live} of a person's may be live: ask \
                 for fewer trials or tiers",
                plan.runs()
            ),
        ));
    }
    Ok(plan)
}

/// Makes the eval `plan` says, started by `by`: each trial's scratch
/// store, then the eval with every trial and its run (see the [module
/// docs](self)); tells the driver of each run and follows the eval. The
/// eval and its trials as made.
///
/// It runs as a task of its own, which this awaits: a caller that goes
/// away (a dropped request) leaves it to finish, so no scratch store is
/// left behind and no run is made that the driver is not told of.
///
/// # Errors
/// 429 `too_many_runs` when the person's runs of evals that have not ended
/// would pass the bound of live runs (the hub's `runs_per_registration`);
/// the store's.
pub async fn start(
    s: &AppState,
    ctx: clax_core::audit::AuditCtx,
    aid: &ArtifactId,
    plan: Plan,
    by: &str,
) -> Result<(Eval, Vec<Trial>), ApiError> {
    let (s, aid, by) = (s.clone(), aid.clone(), by.to_string());
    tokio::spawn(async move { start_now(&s, ctx, &aid, plan, &by).await })
        .await
        .map_err(|e| ApiError::from(CoreError::InvalidContext(format!("an eval's start: {e}"))))?
}

/// [`start`], in the task it runs in.
async fn start_now(
    s: &AppState,
    ctx: clax_core::audit::AuditCtx,
    aid: &ArtifactId,
    plan: Plan,
    by: &str,
) -> Result<(Eval, Vec<Trial>), ApiError> {
    let id = clax_core::new_ulid();
    let _starting = Starting::new(&id);
    let home = s.home.clone();
    let mut trials: Vec<(
        String,
        EvalCase,
        ResolvedAgent,
        ModelTier,
        String,
        KeySource,
        u32,
    )> = Vec::new();
    for c in &plan.cases {
        for (tier, model, key) in &c.tiers {
            for n in 1..=c.trials {
                trials.push((
                    c.name.clone(),
                    c.case.clone(),
                    c.resolved.clone(),
                    *tier,
                    model.clone(),
                    *key,
                    n,
                ));
            }
        }
    }
    // The scratch stores, before anything names them, made on a blocking
    // thread.
    let seeds: Vec<(String, clax_pack::Store)> = trials
        .iter()
        .enumerate()
        .map(|(i, (_, case, ..))| (format!("{id}/{}", i + 1), case.fixture.clone()))
        .collect();
    let home2 = home.clone();
    let made = tokio::task::spawn_blocking(move || {
        for (trial, seed) in &seeds {
            let path = scratch_path(&home2, trial)
                .ok_or(CoreError::InvalidContext(format!("no store for {trial}")))?;
            clax_pack_run::ScratchDocs::at(&path, seed)?;
        }
        Ok::<(), CoreError>(())
    })
    .await
    .map_err(|e| CoreError::InvalidContext(format!("the scratch stores: {e}")))
    .and_then(|r| r);
    if let Err(e) = made {
        remove_stores(&home, &id).await;
        return Err(e.into());
    }
    let (aid2, id2, by2) = (aid.clone(), id.clone(), by.to_string());
    let max_live = s.bot_surfaces.limits().runs_per_registration;
    let made = s
        .store_call(move |st| {
            let mut new_trials = Vec::with_capacity(trials.len());
            for (i, (case_name, case, resolved, tier, model, key, n)) in
                trials.into_iter().enumerate()
            {
                let fixture = Fixture {
                    trial: format!("{id2}/{}", i + 1),
                    page: case.page.clone(),
                };
                let mut resolved = resolved;
                resolved.tier = tier;
                let held = resolved.ops.clone();
                let bindings = crate::routes::agent_runs::bindings_of(
                    st,
                    &aid2,
                    &resolved,
                    held,
                    None,
                    None,
                    Some(&fixture),
                )?;
                new_trials.push(NewTrial {
                    case: case_name,
                    tier: tier.as_str().to_string(),
                    trial: n,
                    run: NewEvalRun {
                        kind: resolved.kind.clone(),
                        request: case.request.clone(),
                        bindings,
                        person: plan.person.clone(),
                        model,
                        key_source: key,
                        started_by: format!("{EVAL_STARTED_BY}{id2}"),
                    },
                });
            }
            st.create_eval(
                &ctx,
                NewEval {
                    id: id2,
                    artifact: aid2,
                    pack: plan.pack,
                    hash: plan.hash,
                    version: plan.version,
                    build: plan.build,
                    by: by2,
                    person: plan.person,
                    trials: new_trials,
                },
                max_live,
                kept_evals(),
            )
        })
        .await;
    let (eval, runs, trials) = match made {
        Ok(made) => made,
        Err(mut e) => {
            remove_stores(&home, &id).await;
            if e.code == clax_store::bot_runs::CODE_TOO_MANY_RUNS {
                e.status = axum::http::StatusCode::TOO_MANY_REQUESTS;
            }
            return Err(e);
        }
    };
    for r in &runs {
        s.bot.runs.started(&r.id);
    }
    tokio::spawn(follow(s.clone(), eval.id.clone()));
    Ok((eval, trials))
}

/// How a trial's run ended, for its judge; `limit` is the cap a run
/// stopped `run_cap` reached, as its stopped step keeps it (`6 steps`).
fn end_of(run: &Run, limit: Option<&str>) -> clax_pack::End {
    use clax_pack::End;
    let reason = run.reason.clone().unwrap_or_default();
    match run.status {
        RunStatus::Finished => End::Finished,
        RunStatus::GaveUp => End::Unfinished(format!("it gave up ({reason})")),
        // A stop at the run's caps (the agent's limits, within the
        // instance's) is the agent's; any other stop (the person's credits,
        // a cancel, the model or the key) says nothing of it.
        RunStatus::Stopped if reason == "run_cap" => End::Unfinished(match limit {
            Some(limit) => format!("it stopped at its limit of {limit} (run_cap)"),
            None => "it stopped at its limits (run_cap)".into(),
        }),
        RunStatus::Stopped => End::Inconclusive(format!("its run was stopped ({reason})")),
        RunStatus::Failed => End::Inconclusive(format!("its run could not go on ({reason})")),
        RunStatus::Queued | RunStatus::Running | RunStatus::Stopping | RunStatus::Parked => {
            End::Inconclusive("its run has not ended".into())
        }
    }
}

/// What trial `t` of `eval` did, as its judge reads it, when its run has
/// ended; `Ok(None)` while it has not. A scratch store that is gone makes
/// it inconclusive; any other failure to read it is an error, and the
/// trial is judged when it is settled again.
fn observe(
    st: &Store,
    home: &Home,
    eval: &Eval,
    t: &Trial,
) -> clax_core::Result<Option<(EvalObserved, i64)>> {
    use clax_pack::End;
    let Some(rid) = &t.run_id else {
        return Ok(None);
    };
    let Some((run, steps)) = st.run_with_steps(rid)? else {
        let gone = EvalObserved {
            end: End::Inconclusive("its run is no longer kept".into()),
            result: None,
            documents: Default::default(),
            calls: Vec::new(),
            steps: 0,
        };
        return Ok(Some((gone, 0)));
    };
    if !run.status.is_terminal() {
        return Ok(None);
    }
    let limit = steps
        .iter()
        .rev()
        .find(|s| s.kind == StepKind::Stopped)
        .and_then(|s| s.payload.as_ref())
        .and_then(|p| p["limit"].as_str());
    let mut end = end_of(&run, limit);
    let result = steps
        .iter()
        .rev()
        .find(|s| s.kind == StepKind::Finish)
        .and_then(|s| s.payload.as_ref())
        .and_then(|p| p.get("result").cloned());
    let trial = format!("{}/{}", eval.id, t.ordinal);
    let documents = match scratch_path(home, &trial)
        .ok_or(CoreError::NotFound)
        .and_then(|p| clax_pack_run::ScratchDocs::existing(&p))
        .and_then(|d| d.documents())
    {
        Ok(docs) => docs,
        Err(CoreError::NotFound) => {
            end = End::Inconclusive("its scratch store could not be read: it is gone".into());
            Default::default()
        }
        Err(e) => return Err(e),
    };
    let calls = st
        .bot_call_ops(rid, clax_bot::host::NOTICE_SEQ)?
        .into_iter()
        .map(|c| c.op)
        .collect();
    let committed = steps
        .iter()
        .filter(|s| s.committed_at.is_some() && matches!(s.kind, StepKind::Turn | StepKind::Script))
        .count();
    Ok(Some((
        EvalObserved {
            end,
            result,
            documents,
            calls,
            steps: u32::try_from(committed).unwrap_or(u32::MAX),
        },
        run.credits_milli,
    )))
}

/// A trial's verdict as kept: its status and report (`{failures:
/// [{assertion, expected, got}], why}`), each text cut short.
fn kept_verdict(j: &Judged) -> (TrialVerdict, Value) {
    let cut = clax_pack_run::cut;
    let verdict = match j.status {
        Status::Passed => TrialVerdict::Passed,
        Status::Failed => TrialVerdict::Failed,
        Status::Inconclusive => TrialVerdict::Inconclusive,
    };
    let failures: Vec<Value> = j
        .failures
        .iter()
        .map(|f| {
            json!({
                "assertion": f.assertion,
                "expected": cut(&f.expected),
                "got": cut(&f.got),
            })
        })
        .collect();
    (
        verdict,
        json!({"failures": failures, "why": j.why.as_deref().map(cut)}),
    )
}

/// Judges every trial of eval `id` whose run has ended and that was not
/// judged; ends the eval once every trial is, and removes its scratch
/// stores. The eval and its trials after.
///
/// # Errors
/// `NotFound` for no such eval; the store's.
pub async fn settle(s: &AppState, id: &str) -> clax_core::Result<(Eval, Vec<Trial>)> {
    let id2 = id.to_string();
    let (eval, trials) = s
        .store
        .call(move |st| {
            let eval = st.pack_eval(&id2)?.ok_or(CoreError::NotFound)?;
            Ok((eval, st.pack_eval_trials(&id2)?))
        })
        .await?;
    let unjudged = trials.iter().any(|t| t.verdict.is_none());
    if unjudged {
        let aid = ArtifactId::parse(&eval.artifact_id)?;
        let (e2, hash) = (eval.clone(), eval.hash.clone());
        let cases = s
            .store
            .call_async(
                move |st| async move { cases_at(&st, &aid, e2.version, &e2.pack, &hash).await },
            )
            .await?;
        let (e2, home) = (eval.clone(), s.home.clone());
        s.store
            .call(move |st| {
                for t in trials.iter().filter(|t| t.verdict.is_none()) {
                    let (seen, credits) = match observe(st, &home, &e2, t) {
                        Ok(Some(seen)) => seen,
                        Ok(None) => continue,
                        // Another settle may have judged it and removed the
                        // eval's stores while this one read: that verdict
                        // stands. Else the failure is this settle's.
                        Err(e) => {
                            let judged = st
                                .pack_eval_trials(&e2.id)?
                                .iter()
                                .any(|now| now.ordinal == t.ordinal && now.verdict.is_some());
                            if judged {
                                continue;
                            }
                            return Err(e);
                        }
                    };
                    let judged = match cases.as_ref().and_then(|c| c.get(&t.case)) {
                        Some(case) => clax_pack::judge_eval(case, &seen),
                        None => Judged {
                            status: Status::Inconclusive,
                            failures: Vec::new(),
                            why: Some("its case could not be read".into()),
                        },
                    };
                    let (verdict, report) = kept_verdict(&judged);
                    st.keep_trial(&e2.id, t.ordinal, verdict, &report, credits)?;
                }
                Ok(())
            })
            .await?;
    }
    let id2 = id.to_string();
    let (mut eval, trials) = s
        .store
        .call(move |st| {
            let eval = st.pack_eval(&id2)?.ok_or(CoreError::NotFound)?;
            Ok((eval, st.pack_eval_trials(&id2)?))
        })
        .await?;
    if trials.iter().all(|t| t.verdict.is_some()) {
        if eval.status == EvalStatus::Running {
            let id2 = id.to_string();
            eval = s
                .store
                .call(move |st| st.end_pack_eval(&id2, EvalStatus::Ended))
                .await?;
        }
        remove_stores(&s.home, id).await;
    }
    Ok((eval, trials))
}

/// Waits for the first trial of `trials` whose run has not ended to end,
/// on the run's events (`run_end`): their subscription ends with the run.
/// With `wait_ms`, at most that long.
pub async fn wait_for_next(s: &AppState, trials: &[Trial], wait_ms: Option<u64>) {
    let Some(rid) = trials
        .iter()
        .filter(|t| t.verdict.is_none())
        .find_map(|t| t.run_id.clone())
    else {
        return;
    };
    let events = s.bot.events.clone();
    let store = s.store.clone();
    let ended = async move {
        loop {
            let Ok(mut sub) = events.subscribe(&store, &rid, None) else {
                return;
            };
            loop {
                match sub.next().await {
                    Ok(Some(_)) => {}
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
        }
    };
    match wait_ms {
        Some(ms) => {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(ms), ended).await;
        }
        None => ended.await,
    }
}

/// Settles eval `id` each time one of its trials' runs ends, until every
/// trial is judged, whatever the eval's status (a cancelled eval's trials
/// are judged as their runs end); a daemon's task. A settle that fails is
/// tried again when the next of its runs ends, or after the longest a
/// read of its state waits. An eval that is gone (its clax deleted) has
/// its runs' drivers told they were asked to stop, and its scratch
/// stores removed.
pub async fn follow(s: AppState, id: String) {
    let mut last: Vec<Trial> = Vec::new();
    loop {
        match settle(&s, &id).await {
            Ok((_, trials)) if trials.iter().all(|t| t.verdict.is_some()) => return,
            Ok((_, trials)) => {
                wait_for_next(&s, &trials, None).await;
                last = trials;
            }
            Err(CoreError::NotFound) => {
                for rid in last
                    .iter()
                    .filter(|t| t.verdict.is_none())
                    .filter_map(|t| t.run_id.as_deref())
                {
                    s.bot.runs.cancelled(rid);
                }
                remove_stores(&s.home, &id).await;
                return;
            }
            Err(e) => {
                tracing::warn!("clax-server: eval {id} could not be settled, tried again: {e}");
                if last.iter().any(|t| t.verdict.is_none()) {
                    wait_for_next(&s, &last, Some(max_wait_ms(&s))).await;
                } else {
                    tokio::time::sleep(std::time::Duration::from_millis(max_wait_ms(&s))).await;
                }
            }
        }
    }
}

/// The IDs of the evals whose start is making their scratch stores, before
/// their rows are written: [`follow_running`]'s sweep leaves them.
static STARTING: std::sync::LazyLock<Mutex<std::collections::BTreeSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::BTreeSet::new()));

/// Holds an eval's ID in [`STARTING`] while it lives.
struct Starting(String);

impl Starting {
    fn new(id: &str) -> Starting {
        STARTING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
        Starting(id.to_string())
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        STARTING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Removes the scratch stores no kept eval names (an eval removed with its
/// clax, or pruned, while no follower was there to remove them), but those
/// of a start making its eval.
async fn sweep(s: &AppState) -> clax_core::Result<()> {
    let dir = s.home.root().join("evals");
    let names = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<String>> {
        match std::fs::read_dir(&dir) {
            Ok(entries) => Ok(entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|e| CoreError::InvalidContext(format!("the evals' directory: {e}")))?
    .map_err(|e| CoreError::InvalidContext(format!("the evals' directory: {e}")))?;
    // A start's ID is in STARTING from before its stores are made until
    // after its eval is written: asked first, a name absent from both is
    // no start's.
    let candidates: Vec<String> = {
        let starting = STARTING.lock().unwrap_or_else(|e| e.into_inner());
        names
            .into_iter()
            .filter(|n| !starting.contains(n))
            .collect()
    };
    let orphans = s
        .store
        .call(move |st| {
            let mut out = Vec::new();
            for n in candidates {
                if st.pack_eval(&n)?.is_none() {
                    out.push(n);
                }
            }
            Ok(out)
        })
        .await?;
    for id in orphans {
        remove_stores(&s.home, &id).await;
    }
    Ok(())
}

/// What a daemon that starts does for evals: removes the scratch stores no
/// kept eval names, then follows every eval still to be settled (running,
/// or stopped with a trial not judged), each settled from its trials' runs
/// and the store as they are now.
pub fn follow_running(s: &AppState) -> tokio::task::JoinHandle<()> {
    let s = s.clone();
    tokio::spawn(async move {
        if let Err(e) = sweep(&s).await {
            tracing::warn!("clax-server: the evals' scratch stores were not swept: {e}");
        }
        let unsettled = match s.store.call(|st| st.pack_evals_to_settle()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("clax-server: the evals to settle could not be read: {e}");
                return;
            }
        };
        for e in unsettled {
            tokio::spawn(follow(s.clone(), e.id));
        }
    })
}

/// Stops eval `id`: each trial's run that has not ended is cancelled, and
/// the eval is `cancelled`, in one transaction
/// (`clax_store::Store::cancel_eval`), so a failure cancels none; the
/// driver is told of each run it asked to stop. Its trials are judged as
/// their runs end (a cancelled run's trial is inconclusive).
///
/// # Errors
/// `NotFound`; the store's.
pub async fn cancel(
    s: &AppState,
    ctx: clax_core::audit::AuditCtx,
    id: &str,
) -> clax_core::Result<Eval> {
    let id2 = id.to_string();
    let (eval, cancelled) = s.store.call(move |st| st.cancel_eval(&ctx, &id2)).await?;
    for rid in &cancelled {
        s.bot.runs.cancelled(rid);
    }
    Ok(eval)
}

/// One tier of a case, as the state shows it.
fn tier_view(tier: &str, trials: &[&Trial], pass: u32) -> (Value, Status) {
    let judged: Vec<Judged> = trials
        .iter()
        .map(|t| Judged {
            status: match t.verdict {
                Some(TrialVerdict::Passed) => Status::Passed,
                Some(TrialVerdict::Failed) => Status::Failed,
                _ => Status::Inconclusive,
            },
            failures: Vec::new(),
            why: None,
        })
        .collect();
    let count = |v: TrialVerdict| trials.iter().filter(|t| t.verdict == Some(v)).count();
    let pending = trials.iter().filter(|t| t.verdict.is_none()).count();
    let status = clax_pack::case_status(&judged, pass);
    let shown = match status {
        Status::Passed => "passed",
        Status::Failed => "failed",
        Status::Inconclusive if pending > 0 => "pending",
        Status::Inconclusive => "inconclusive",
    };
    let failures: Vec<Value> = trials
        .iter()
        .filter(|t| {
            matches!(
                t.verdict,
                Some(TrialVerdict::Failed | TrialVerdict::Inconclusive)
            )
        })
        .map(|t| {
            json!({
                "trial": t.trial,
                "verdict": t.verdict,
                "failures": t.report["failures"],
                "why": t.report["why"],
            })
        })
        .collect();
    (
        json!({
            "tier": tier,
            "trials": trials.len(),
            "passed": count(TrialVerdict::Passed),
            "failed": count(TrialVerdict::Failed),
            "inconclusive": count(TrialVerdict::Inconclusive),
            "pending": pending,
            "status": shown,
            "failures": failures,
        }),
        if pending > 0 && status == Status::Inconclusive {
            Status::Inconclusive
        } else {
            status
        },
    )
}

/// Eval `eval` with `trials` as the routes show it: `{eval, pack, hash,
/// build, status, created_at, ended_at, cases: [{name, pass, tiers:
/// [{tier, trials, passed, failed, inconclusive, pending, status,
/// failures: [{trial, verdict, failures, why}]}], cheapest}], trials:
/// [{ordinal, case, tier, trial, run, verdict, failures, why,
/// credits_milli}], credits_milli}`. `pass` is the case's, at most the
/// trials it ran at a tier.
pub async fn view(s: &AppState, eval: &Eval, trials: &[Trial]) -> Value {
    let cases = match ArtifactId::parse(&eval.artifact_id) {
        Ok(aid) => {
            let (e2, hash) = (eval.clone(), eval.hash.clone());
            s.store
                .call_async(move |st| async move {
                    cases_at(&st, &aid, e2.version, &e2.pack, &hash).await
                })
                .await
                .ok()
                .flatten()
        }
        Err(_) => None,
    };
    let mut by_case: BTreeMap<&str, Vec<&Trial>> = BTreeMap::new();
    for t in trials {
        by_case.entry(&t.case).or_default().push(t);
    }
    let mut out_cases = Vec::new();
    for (name, ts) in &by_case {
        let mut tiers: Vec<&str> = Vec::new();
        for t in ts {
            if !tiers.contains(&t.tier.as_str()) {
                tiers.push(&t.tier);
            }
        }
        let case_pass = cases
            .as_ref()
            .and_then(|c| c.get(*name))
            .map_or(u32::MAX, |c| c.pass);
        let mut tier_views = Vec::new();
        let mut statuses = Vec::new();
        for tier in &tiers {
            let at: Vec<&Trial> = ts.iter().filter(|t| t.tier == *tier).copied().collect();
            let pass = case_pass.min(u32::try_from(at.len()).unwrap_or(u32::MAX));
            let (v, status) = tier_view(tier, &at, pass);
            tier_views.push(v);
            if let Some(t) = ModelTier::parse(tier) {
                statuses.push((t, status));
            }
        }
        let first = ts.iter().filter(|t| t.tier == tiers[0]).count();
        out_cases.push(json!({
            "name": name,
            "pass": case_pass.min(u32::try_from(first).unwrap_or(u32::MAX)),
            "tiers": tier_views,
            "cheapest": clax_pack::cheapest(&statuses).map(ModelTier::as_str),
        }));
    }
    let credits: i64 = trials.iter().filter_map(|t| t.credits_milli).sum();
    json!({
        "eval": eval.id,
        "pack": eval.pack,
        "hash": eval.hash,
        "build": eval.build,
        "status": eval.status,
        "created_at": eval.created_at,
        "ended_at": eval.ended_at,
        "cases": out_cases,
        "trials": trials.iter().map(|t| json!({
            "ordinal": t.ordinal,
            "case": t.case,
            "tier": t.tier,
            "trial": t.trial,
            "run": t.run_id,
            "verdict": t.verdict,
            "failures": t.report["failures"],
            "why": t.report["why"],
            "credits_milli": t.credits_milli,
        })).collect::<Vec<_>>(),
        "credits_milli": credits,
    })
}
