//! A daemon's checker of proposed versions (`clax_store::candidates`;
//! docs/superpowers/specs/2026-12-03-proposed-versions-design.md).
//!
//! - **Installed** with the version check ([`install`]): the store hands
//!   each candidate it proposes to [`Checker::start`], which settles it
//!   on the runtime ([`clax_store::Store::settle_candidate_async`]): its
//!   checks (those registered with the store, `clax_core::checks`) run
//!   against its branch, outside the artifact's content lock, and then it
//!   is accepted or refused.
//! - **Once per process.** A candidate being settled is not started
//!   again; one a previous process left checking is started at
//!   [`install`], and its checks already decided run nothing again. The
//!   native daemon's pruner hands every candidate still checking to the
//!   checker again on each of its passes
//!   ([`clax_store::Store::resume_checking_candidates`]), so one whose
//!   settling failed is settled then, as the Worker's alarm settles it.
//! - **On the Worker** the store hands it over the same way (settled in a
//!   task of the object's, which a waiting publish keeps alive), and the
//!   instance's alarm settles each still checking in its own time
//!   ([`Checker::settle_due`]), wanted while one is: a candidate an
//!   eviction cut short is settled by the next alarm, running only the
//!   checks it has not decided.
//! - **Told.** A `candidate` event follows its proposal, each check's
//!   decision and its settling; an accepted one is followed by the
//!   `version` event and the thread events a publish gives, and its
//!   public twin is updated as a publish's is.
//! - **A ClaxBot call answered.** A candidate a run's `draft.publish`
//!   proposed answers that call when it settles (`{version}`, or its
//!   refusal worded as the call's failure, [`call_failure`]) in the
//!   settling transaction, and the run is woken: its step runs again
//!   and reads the answer.

use clax_core::ArtifactId;
use clax_core::events::Event;
use clax_http::state::AppState;
use clax_store::Store;
use clax_store::candidates::{Candidate, CandidateState, Settled};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// Settles candidates on a daemon's runtime (see the [module docs](self)).
#[derive(Clone)]
pub struct Checker {
    state: AppState,
    settling: Arc<Mutex<HashSet<String>>>,
    /// The runtime a candidate is settled on: the one the checker was
    /// installed on (the store hands candidates over from its workers,
    /// which are on none).
    runtime: Option<clax_rt::Handle>,
}

/// A candidate's place in [`Checker`]'s `settling` set, held while one
/// settle of it runs and given up when dropped ([`Checker::claim`]).
struct Claim {
    settling: Arc<Mutex<HashSet<String>>>,
    id: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.settling
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Installs a [`Checker`] on `state`'s store, and starts every candidate
/// a previous process left checking; the checker, for whoever drives it
/// on a timer ([`Checker::settle_due`]).
pub fn install(state: &AppState) -> Checker {
    let checker = Checker {
        state: state.clone(),
        settling: Arc::new(Mutex::new(HashSet::new())),
        runtime: clax_rt::Handle::try_current().ok(),
    };
    let runner = checker.clone();
    state
        .store
        .set_candidate_runner(Arc::new(move |_aid: &ArtifactId, id: &str| {
            runner.start(id)
        }));
    match state.store.checking_candidates() {
        Ok(left) => {
            for c in left {
                checker.start(&c.id);
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not read the candidates left checking"),
    }
    checker
}

/// The `candidate` event of `cand`, its checks counted in `st`.
pub fn event_of(st: &Store, cand: &Candidate) -> Event {
    let checks = st.candidate_checks(&cand.id).unwrap_or_default();
    let done = checks
        .iter()
        .filter(|c| c.state.decided())
        .count();
    Event::Candidate {
        artifact_id: cand.artifact_id.clone(),
        candidate_id: cand.id.clone(),
        state: cand.state.as_str().to_string(),
        checks_done: u32::try_from(done).unwrap_or(u32::MAX),
        checks_total: u32::try_from(checks.len()).unwrap_or(u32::MAX),
    }
}

/// What the ClaxBot call that proposed `cand`, refused, is answered: the
/// refusal a publish of the same files gives
/// ([`clax_store::candidates::refusal_error`]) as a script is told it
/// ([`clax_bot::host::host_error`]), as the run's journal keeps a failure.
pub fn call_failure(cand: &Candidate) -> serde_json::Value {
    let e = clax_bot::host::host_error(&clax_store::candidates::refusal_error(cand));
    let mut v = serde_json::json!({"code": e.code, "message": e.message});
    if e.retryable {
        v["retryable"] = serde_json::json!(true);
    }
    v
}

impl Checker {
    /// Settles, one after the other in the order they were proposed,
    /// every candidate still checking that this process is not settling
    /// already: what a Worker's alarm runs. Whether any is still checking
    /// after (one being settled elsewhere in the process, or one whose
    /// settling failed), so the alarm is wanted again.
    pub async fn settle_due(&self) -> bool {
        let left = match self
            .state
            .store
            .call(clax_store::Store::checking_candidates)
            .await
        {
            Ok(left) => left,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the candidates left checking");
                return true;
            }
        };
        for c in left {
            let Some(_claim) = self.claim(&c.id) else {
                continue;
            };
            if let Err(e) = self.settle(&c.id).await {
                tracing::warn!(candidate = c.id, error = %e, "a candidate was not settled");
            }
        }
        self.state
            .store
            .call(clax_store::Store::any_candidate_checking)
            .await
            .unwrap_or(true)
    }

    /// Starts settling candidate `id` on the runtime, unless it is being
    /// settled already.
    pub fn start(&self, id: &str) {
        let Some(claim) = self.claim(id) else {
            return;
        };
        let (me, id) = (self.clone(), id.to_string());
        let job = async move {
            let _claim = claim;
            if let Err(e) = me.settle(&id).await {
                tracing::warn!(candidate = id, error = %e, "a candidate was not settled");
            }
        };
        match &self.runtime {
            Some(rt) => {
                rt.spawn(job);
            }
            None => {
                clax_rt::spawn(job);
            }
        }
    }

    /// Whether a settle of candidate `id` runs in this process.
    #[must_use]
    pub fn settling(&self, id: &str) -> bool {
        self.settling
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    /// Claims candidate `id` for one settle: `None` while another holds
    /// it. The claim is given up when it is dropped, a settle cut short
    /// (the future that held it dropped part way) included, so the
    /// candidate is settled again by the next [`Checker::settle_due`] or
    /// [`Checker::start`].
    fn claim(&self, id: &str) -> Option<Claim> {
        let mut settling = self.settling.lock().unwrap_or_else(|e| e.into_inner());
        settling.insert(id.to_string()).then(|| Claim {
            settling: self.settling.clone(),
            id: id.to_string(),
        })
    }

    async fn settle(&self, id: &str) -> clax_core::Result<()> {
        let events = self.state.events.clone();
        let cid = id.to_string();
        let settled = self
            .state
            .store
            .call_async(move |st| async move {
                let told = events.clone();
                let tell_store = st.clone();
                let on_check = move |c: &Candidate| told.publish(event_of(&tell_store, c));
                // Recorded as whoever proposed it, as their publish is.
                let ctx = st.candidate_ctx(&cid)?;
                st.settle_candidate_async(&ctx, &cid, &on_check, &call_failure)
                    .await
            })
            .await?;
        let s = &self.state;
        let settled_cand = match &settled {
            Settled::Published(made) => &made.0,
            Settled::Refused(c) | Settled::Already(c) => c,
        };
        if let Some(run) = &settled_cand.bot_run {
            s.bot.runs.started(run);
        }
        match settled {
            Settled::Published(made) => {
                let (cand, artifact, version) = *made;
                let ctx = s.feedback_ctx();
                let (events, addresses) = (s.events.clone(), version.addresses.clone());
                let told = cand.clone();
                s.store
                    .call(move |st| {
                        events.publish(event_of(st, &told));
                        events.publish(Event::Version {
                            artifact_id: artifact.id.clone(),
                            n: version.n,
                            by_page: told.publish["by_page"].as_bool().unwrap_or(false),
                            title: Some(artifact.title.clone()),
                            at: Some(version.created_at.clone()),
                        });
                        for tid in &addresses {
                            if let Some(t) = st.get_thread(tid)? {
                                crate::routes::threads::publish_thread(&ctx, st, &t);
                            }
                        }
                        Ok(())
                    })
                    .await?;
                if let Ok(aid) = ArtifactId::parse(&cand.artifact_id) {
                    crate::public::after_publish(s, &aid);
                }
            }
            Settled::Refused(cand) | Settled::Already(cand) => {
                if cand.state != CandidateState::Checking {
                    let events = s.events.clone();
                    s.store
                        .call(move |st| {
                            events.publish(event_of(st, &cand));
                            Ok(())
                        })
                        .await?;
                }
            }
        }
        Ok(())
    }
}
