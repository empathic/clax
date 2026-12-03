use super::*;
use crate::bot_runs::{Bindings, RunStatus, StoredBinding};
use crate::credits::KeySource;
use crate::test_util::{DAEMON, store, store_with_clock};
use clax_core::publish::{PublishRequest, validate};
use clax_core::working::ManualClock;
use serde_json::json;
use std::sync::Arc;

const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BUILD: &str = "0.7.1+lib.1+quickjs";
const OWNER: &str = "owner";

fn artifact(st: &Store) -> ArtifactId {
    let req: PublishRequest = serde_json::from_value(json!({
        "title": "Board", "files": {"index.html": {"content": "<p>1", "encoding": "utf8"}},
    }))
    .unwrap();
    let made = st
        .create_artifact(DAEMON, validate(req).unwrap(), None)
        .unwrap();
    ArtifactId::parse(&made.0.id).unwrap()
}

fn run(eval: &str) -> NewEvalRun {
    NewEvalRun {
        kind: "board.task".into(),
        request: json!({"ask": "Tidy"}),
        bindings: Bindings::bound(vec![StoredBinding::bound(
            "board",
            Some(HASH.into()),
            None,
            None,
            json!({"fixture": {"trial": format!("{eval}/1")}}),
            vec!["board.move".into()],
        )])
        .unwrap(),
        person: OWNER.into(),
        model: "claude-sonnet-5-5".into(),
        key_source: KeySource::Instance,
        started_by: format!("eval:{eval}"),
    }
}

fn new_eval(aid: &ArtifactId, id: &str, trials: u32) -> NewEval {
    NewEval {
        id: id.into(),
        artifact: aid.clone(),
        pack: "board".into(),
        hash: HASH.into(),
        version: 1,
        build: BUILD.into(),
        by: "owner".into(),
        person: OWNER.into(),
        trials: (1..=trials)
            .map(|t| NewTrial {
                case: "groom".into(),
                tier: "quick".into(),
                trial: t,
                run: run(id),
            })
            .collect(),
    }
}

/// An eval, its trials and their runs are made together: each run queued
/// with no artifact, started by the eval; a trial is judged once.
#[test]
fn an_eval_is_made_with_its_trials_and_their_runs_and_judged_once() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let (eval, runs, made) = st
        .create_eval(DAEMON, new_eval(&aid, "E1", 2), 16, 20)
        .unwrap();
    assert_eq!(
        (eval.status, eval.hash.as_str(), eval.version),
        (EvalStatus::Running, HASH, 1)
    );
    assert_eq!(runs.len(), 2);
    for r in &runs {
        assert_eq!(r.status, RunStatus::Queued);
        assert_eq!(r.artifact(), None, "a trial's run has no artifact");
    }
    assert!(st.runs_for_artifact(aid.as_str(), 10).unwrap().is_empty());
    let trials = st.pack_eval_trials("E1").unwrap();
    assert_eq!(made, trials, "the trials as made");
    assert_eq!(
        trials
            .iter()
            .map(|t| (t.trial, t.ordinal, t.run_id.clone(), t.verdict))
            .collect::<Vec<_>>(),
        vec![
            (1, 1, Some(runs[0].id.clone()), None),
            (2, 2, Some(runs[1].id.clone()), None)
        ]
    );
    let report = json!({"failures": []});
    assert!(
        st.keep_trial("E1", 1, TrialVerdict::Passed, &report, 120)
            .unwrap()
    );
    assert!(
        !st.keep_trial("E1", 1, TrialVerdict::Failed, &json!({}), 0)
            .unwrap(),
        "judged once"
    );
    let t = &st.pack_eval_trials("E1").unwrap()[0];
    assert_eq!(
        (t.verdict, &t.report, t.credits_milli),
        (Some(TrialVerdict::Passed), &report, Some(120))
    );
    let ended = st.end_pack_eval("E1", EvalStatus::Ended).unwrap();
    assert_eq!(ended.status, EvalStatus::Ended);
    assert!(ended.ended_at.is_some());
    // Ending again changes nothing.
    assert_eq!(
        st.end_pack_eval("E1", EvalStatus::Cancelled).unwrap(),
        ended
    );
    assert!(st.running_pack_evals().unwrap().is_empty());
}

/// A person's runs of evals that have not ended, with the new ones, are
/// held to the bound; past it nothing is written.
#[test]
fn a_start_past_the_live_bound_makes_nothing() {
    let (_d, st) = store();
    let aid = artifact(&st);
    st.create_eval(DAEMON, new_eval(&aid, "E1", 3), 4, 20)
        .unwrap();
    let refused = st
        .create_eval(DAEMON, new_eval(&aid, "E2", 2), 4, 20)
        .unwrap_err();
    assert!(
        matches!(refused, CoreError::Invalid { code, .. } if code == CODE_TOO_MANY_RUNS),
        "{refused:?}"
    );
    assert_eq!(st.pack_eval("E2").unwrap(), None);
    assert!(st.pack_eval_trials("E2").unwrap().is_empty());
    st.create_eval(DAEMON, new_eval(&aid, "E3", 1), 4, 20)
        .unwrap();
}

/// Of a pack's evals, the newest few that are not running are kept, and
/// every running one; the artifact's delete removes them all.
#[test]
fn a_pack_keeps_its_newest_evals_and_an_artifact_s_delete_removes_them() {
    let clock = Arc::new(ManualClock::at("2026-12-01T00:00:00Z"));
    let (_d, st) = store_with_clock(clock.clone());
    let aid = artifact(&st);
    for id in ["E1", "E2", "E3"] {
        st.create_eval(DAEMON, new_eval(&aid, id, 1), 16, 2)
            .unwrap();
        st.keep_trial(id, 1, TrialVerdict::Passed, &json!({}), 0)
            .unwrap();
        st.end_pack_eval(id, EvalStatus::Ended).unwrap();
        clock.advance(1);
    }
    st.create_eval(DAEMON, new_eval(&aid, "E4", 1), 16, 2)
        .unwrap();
    let kept: Vec<String> = st
        .pack_evals_of(&aid, "board")
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(
        kept,
        ["E4", "E3", "E2"],
        "the running one and the newest two"
    );
    assert!(st.pack_eval_trials("E1").unwrap().is_empty());
    st.delete_artifact(DAEMON, &aid).unwrap();
    assert!(st.pack_evals_of(&aid, "board").unwrap().is_empty());
    assert_eq!(st.pack_eval("E4").unwrap(), None);
}

/// Evals are listed and pruned in the order they were made, never by the
/// clock: made in one tick, the newest is still first, whatever its ID.
#[test]
fn evals_are_ordered_as_they_were_made_not_by_time_or_id() {
    let (_d, st) = store_with_clock(Arc::new(ManualClock::at("2026-12-01T00:00:00Z")));
    let aid = artifact(&st);
    for id in ["E3", "E2", "E1"] {
        st.create_eval(DAEMON, new_eval(&aid, id, 1), 16, 2)
            .unwrap();
        st.keep_trial(id, 1, TrialVerdict::Passed, &json!({}), 0)
            .unwrap();
        st.end_pack_eval(id, EvalStatus::Ended).unwrap();
    }
    st.create_eval(DAEMON, new_eval(&aid, "E0", 1), 16, 2)
        .unwrap();
    let kept: Vec<String> = st
        .pack_evals_of(&aid, "board")
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(
        kept,
        ["E0", "E1", "E2"],
        "the running one and the newest two, newest first"
    );
}

/// An eval stopped with a trial not yet judged is kept, however many
/// newer evals end, until its trials are judged: it is still to be
/// settled.
#[test]
fn an_eval_with_a_trial_not_judged_is_never_pruned() {
    let clock = Arc::new(ManualClock::at("2026-12-01T00:00:00Z"));
    let (_d, st) = store_with_clock(clock.clone());
    let aid = artifact(&st);
    st.create_eval(DAEMON, new_eval(&aid, "E1", 1), 16, 2)
        .unwrap();
    st.cancel_eval(DAEMON, "E1").unwrap();
    for id in ["E2", "E3", "E4"] {
        clock.advance(1);
        st.create_eval(DAEMON, new_eval(&aid, id, 1), 16, 2)
            .unwrap();
        st.keep_trial(id, 1, TrialVerdict::Passed, &json!({}), 0)
            .unwrap();
        st.end_pack_eval(id, EvalStatus::Ended).unwrap();
    }
    clock.advance(1);
    st.create_eval(DAEMON, new_eval(&aid, "E5", 1), 16, 2)
        .unwrap();
    assert!(st.pack_eval("E1").unwrap().is_some(), "E1 was pruned");
    assert_eq!(st.pack_eval_trials("E1").unwrap().len(), 1);
    assert_eq!(
        st.pack_evals_to_settle()
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        ["E1", "E5"]
    );
}

/// A run that is not an eval's, or with no trial, is not made.
#[test]
fn a_trial_s_run_is_started_by_its_eval() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let mut bad = new_eval(&aid, "E1", 1);
    bad.trials[0].run.started_by = "agent:x".into();
    assert!(st.create_eval(DAEMON, bad, 16, 20).is_err());
    assert_eq!(st.pack_eval("E1").unwrap(), None);
    let none = new_eval(&aid, "E1", 0);
    assert!(st.create_eval(DAEMON, none, 16, 20).is_err());
}

/// The journal's calls of a run, in order, below a place.
#[test]
fn a_run_s_calls_are_listed_in_order_below_a_place() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let (_, runs, _) = st
        .create_eval(DAEMON, new_eval(&aid, "E1", 1), 16, 20)
        .unwrap();
    assert!(st.bot_call_ops(&runs[0].id, 1_000_000).unwrap().is_empty());
}

/// An eval is stopped in one transaction: each of its runs that has not
/// ended is asked to stop and named, once, and the eval is cancelled.
#[test]
fn an_eval_s_cancel_stops_its_runs_together_and_names_them_once() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let (_, runs, _) = st
        .create_eval(DAEMON, new_eval(&aid, "E1", 2), 16, 20)
        .unwrap();
    let (eval, stopped) = st.cancel_eval(DAEMON, "E1").unwrap();
    assert_eq!(eval.status, EvalStatus::Cancelled);
    assert_eq!(
        stopped,
        runs.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    );
    for r in &runs {
        assert_eq!(st.run(&r.id).unwrap().unwrap().status, RunStatus::Stopping);
    }
    let (again, none) = st.cancel_eval(DAEMON, "E1").unwrap();
    assert_eq!((again, none), (eval, Vec::<String>::new()));
    assert!(matches!(
        st.cancel_eval(DAEMON, "E9"),
        Err(CoreError::NotFound)
    ));
}

/// An eval is to be settled while it runs, and once stopped while a trial
/// is not judged; an eval every trial of which is judged is not.
#[test]
fn an_eval_is_settled_until_every_trial_is_judged_whatever_its_status() {
    let (_d, st) = store();
    let aid = artifact(&st);
    st.create_eval(DAEMON, new_eval(&aid, "E1", 1), 16, 20)
        .unwrap();
    st.create_eval(DAEMON, new_eval(&aid, "E2", 1), 16, 20)
        .unwrap();
    let ids = |st: &Store| -> Vec<String> {
        st.pack_evals_to_settle()
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect()
    };
    assert_eq!(ids(&st), ["E1", "E2"]);
    st.cancel_eval(DAEMON, "E1").unwrap();
    assert_eq!(ids(&st), ["E1", "E2"], "cancelled, its trial unjudged");
    st.keep_trial("E1", 1, TrialVerdict::Inconclusive, &json!({}), 0)
        .unwrap();
    assert_eq!(ids(&st), ["E2"]);
}

/// Deleting the artifact asks its evals' runs to stop, in the delete's
/// transaction, and names them, so their drivers are told at once: none
/// of them goes on spending.
#[test]
fn an_artifact_s_delete_stops_its_evals_runs() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let (_, runs, _) = st
        .create_eval(DAEMON, new_eval(&aid, "E1", 2), 16, 20)
        .unwrap();
    let stopped = st.block_on(st.delete_artifact_async(DAEMON, &aid)).unwrap();
    assert_eq!(
        stopped,
        runs.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    );
    for r in &runs {
        assert_eq!(st.run(&r.id).unwrap().unwrap().status, RunStatus::Stopping);
    }
}
