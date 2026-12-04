use super::*;
use crate::test_util::{DAEMON, store};
use clax_core::publish::{PublishRequest, validate};
use serde_json::json;

const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BUILD: &str = "0.7.1+lib.1+quickjs";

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

fn files() -> BTreeMap<String, FileMeta> {
    let meta = |size: u64, sha: char| FileMeta {
        content_type: "text/plain".into(),
        size,
        sha256: Some(sha.to_string().repeat(64)),
    };
    BTreeMap::from([
        ("index.html".to_string(), meta(4, 'b')),
        ("packs/board/pack.json".to_string(), meta(9, 'c')),
    ])
}

fn new_candidate(aid: &ArtifactId, id: &str, base: u32) -> NewCandidate {
    NewCandidate {
        id: id.into(),
        artifact: aid.clone(),
        base,
        publish: json!({"note": "Add the done column"}),
        files: files(),
        carried: vec!["index.html".into()],
        person: Some("*owner".into()),
        session_id: None,
        bot: None,
        call: None,
        payer: Some(Payer::Person("*owner".into())),
        commit: None,
        checks: vec![NewCheck::cases("board", HASH, BUILD)],
    }
}

fn result(state: CheckState, passed: u32, total: u32, failing: &[&str]) -> CheckResult {
    CheckResult {
        state,
        passed: Some(passed),
        total: Some(total),
        failing: failing
            .iter()
            .map(|n| Failing {
                name: (*n).into(),
                code: "failed".into(),
            })
            .collect(),
        compute: Some(2048),
        credits_milli: Some(1),
        charged: Some(Payer::Person("*owner".into())),
    }
}

/// The kinds and bodies of the events recorded after `seq`.
fn events(st: &Store, seq: i64) -> Vec<(String, Value)> {
    st.events_after(seq, 100)
        .unwrap()
        .into_iter()
        .map(|r| (r.kind, serde_json::from_str(&r.body).unwrap()))
        .collect()
}

fn last_seq(st: &Store) -> i64 {
    st.events_after(0, 10_000)
        .unwrap()
        .last()
        .map_or(0, |r| r.seq)
}

#[test]
fn a_proposed_candidate_is_checking_with_its_checks_started_and_recorded() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    let before = last_seq(&st);
    let (cand, checks) = st
        .propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    assert_eq!(cand.state, CandidateState::Checking);
    assert_eq!(cand.base, 1);
    assert_eq!(cand.payer(), Some(Payer::Person("*owner".into())));
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].name, "cases:board");
    assert_eq!(checks[0].state, CheckState::Running);
    let ev = events(&st, before);
    let kinds: Vec<&str> = ev.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(kinds, ["version.propose", "check.start"]);
    let propose = &ev[0].1;
    assert_eq!(propose["candidate"], "c1");
    assert_eq!(propose["base"], 1);
    assert_eq!(
        propose["files"]["index.html"]["sha256"],
        format!("sha256:{}", "b".repeat(64))
    );
    assert_eq!(propose["files"]["index.html"]["size"], 4);
    assert_eq!(ev[1].1["candidate"], "c1");
    assert_eq!(ev[1].1["check"], checks[0].id.as_str());
    assert_eq!(ev[1].1["hash"], HASH);
    // The version is untouched: still 1.
    assert_eq!(st.get_artifact(&aid).unwrap().unwrap().current_version, 1);
    assert_eq!(st.checking_candidates().unwrap()[0].id, "c1");
}

#[test]
fn a_candidate_on_a_base_that_is_not_current_is_a_conflict_and_records_nothing() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    let before = last_seq(&st);
    let err = st
        .propose_candidate(DAEMON, new_candidate(&aid, "c1", 0))
        .unwrap_err();
    assert!(matches!(err, CoreError::Conflict { current: 1 }), "{err:?}");
    assert!(events(&st, before).is_empty());
    assert!(st.candidate("c1").unwrap().is_none());
}

#[test]
fn a_failed_check_refuses_its_candidate_with_its_detail_and_no_version() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    let (_, checks) = st
        .propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    let before = last_seq(&st);
    let decided = st
        .decide_check(
            DAEMON,
            &checks[0].id,
            &result(CheckState::Failed, 1, 2, &["move-to-doing"]),
        )
        .unwrap();
    assert_eq!(decided.state, CheckState::Failed);
    assert_eq!(decided.failing[0].name, "move-to-doing");
    let detail = json!({"packs": [{"pack": "board", "passed": 1, "total": 2,
        "cases": [{"name": "move-to-doing", "expected": {"result": 1}, "got": {"result": 2}}]}]});
    let refused = st
        .refuse_candidate(DAEMON, "c1", "tests_failed", Some(&detail), None)
        .unwrap();
    assert_eq!(refused.state, CandidateState::Refused);
    assert_eq!(refused.reason.as_deref(), Some("tests_failed"));
    assert_eq!(refused.detail, Some(detail));
    assert!(refused.settled_at.is_some());
    assert_eq!(st.get_artifact(&aid).unwrap().unwrap().current_version, 1);
    let ev = events(&st, before);
    let kinds: Vec<&str> = ev.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(kinds, ["check.result", "version.refuse"]);
    assert_eq!(ev[0].1["outcome"], "failed");
    assert_eq!(ev[0].1["passed"], 1);
    assert_eq!(ev[0].1["total"], 2);
    assert_eq!(
        ev[0].1["failing"],
        json!([{"name": "move-to-doing", "code": "failed"}])
    );
    assert_eq!(ev[0].1["charged"], "*owner");
    // The event names, counts and codes; never the case's values.
    assert!(ev[0].1.get("expected").is_none() && ev[1].1.get("detail").is_none());
    assert_eq!(ev[1].1["reason"], "tests_failed");
    assert_eq!(ev[1].1["failed"], json!(["cases:board"]));
    // Settled once: a second refusal or decision records nothing.
    let seq = last_seq(&st);
    st.refuse_candidate(DAEMON, "c1", "conflict", None, Some(2))
        .unwrap();
    st.decide_check(
        DAEMON,
        &checks[0].id,
        &result(CheckState::Passed, 2, 2, &[]),
    )
    .unwrap();
    assert!(events(&st, seq).is_empty());
    assert!(st.checking_candidates().unwrap().is_empty());
}

/// Candidates still checking are handed to the runner again (the native
/// daemon's pruner does it, as the Worker's alarm settles them), so one
/// whose settling failed is settled later; settled ones are not.
#[test]
fn candidates_still_checking_are_handed_to_the_runner_again() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    assert_eq!(st.resume_checking_candidates().unwrap(), 0, "no runner");
    let handed: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::default();
    let seen = handed.clone();
    st.set_candidate_runner(std::sync::Arc::new(move |_: &ArtifactId, id: &str| {
        seen.lock().unwrap().push(id.to_string());
    }));
    st.propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    st.propose_candidate(DAEMON, new_candidate(&aid, "c2", 1))
        .unwrap();
    st.refuse_candidate(DAEMON, "c2", REASON_CONFLICT, None, Some(1))
        .unwrap();
    assert_eq!(st.resume_checking_candidates().unwrap(), 1);
    assert_eq!(*handed.lock().unwrap(), ["c1"]);
}

#[test]
fn a_refusal_for_another_reason_skips_the_checks_still_running() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    st.propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    let before = last_seq(&st);
    st.refuse_candidate(
        DAEMON,
        "c1",
        REASON_CONFLICT,
        Some(&json!({"current": 2})),
        Some(2),
    )
    .unwrap();
    let checks = st.candidate_checks("c1").unwrap();
    assert_eq!(checks[0].state, CheckState::Skipped);
    let ev = events(&st, before);
    assert_eq!(ev[0].0, "check.result");
    assert_eq!(ev[0].1["outcome"], "skipped");
    assert_eq!(ev[1].0, "version.refuse");
    assert_eq!(ev[1].1["current"], 2);
    assert_eq!(ev[1].1["failed"], json!([]));
}

#[test]
fn a_version_is_checked_again_on_a_new_build() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    let check = st
        .start_version_check(DAEMON, &aid, 1, &NewCheck::cases("board", HASH, "next"))
        .unwrap();
    assert_eq!(check.version_n, Some(1));
    assert!(check.candidate_id.is_none());
    st.decide_check(DAEMON, &check.id, &result(CheckState::Passed, 3, 3, &[]))
        .unwrap();
    let kept = st.version_checks(&aid, 1).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, CheckState::Passed);
    assert!(
        st.start_version_check(DAEMON, &aid, 9, &NewCheck::cases("board", HASH, "next"))
            .is_err()
    );
}

#[test]
fn a_refused_candidates_detail_goes_with_its_branch_and_its_row_stays() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    st.propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    st.refuse_candidate(
        DAEMON,
        "c1",
        "tests_failed",
        Some(&json!({"packs": []})),
        None,
    )
    .unwrap();
    assert!(
        st.drop_refused_candidates("2000-01-01T00:00:00Z")
            .unwrap()
            .is_empty()
    );
    let dropped = st.drop_refused_candidates("9999-01-01T00:00:00Z").unwrap();
    assert_eq!(dropped, vec![(aid.as_str().to_string(), "c1".to_string())]);
    let kept = st.candidate("c1").unwrap().unwrap();
    assert!(kept.detail.is_none() && kept.files_dropped_at.is_some());
    assert_eq!(kept.reason.as_deref(), Some("tests_failed"));
    assert!(
        st.drop_refused_candidates("9999-01-01T00:00:00Z")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn deleting_the_artifact_removes_its_candidates() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    st.propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    st.delete_artifact(DAEMON, &aid).unwrap();
    assert!(st.candidate("c1").unwrap().is_none());
    assert!(st.candidate_checks("c1").unwrap().is_empty());
}

fn next(note: &str, if_version: u32) -> clax_core::publish::ValidatedPublish {
    let req: PublishRequest = serde_json::from_value(json!({
        "if_version": if_version, "note": note,
        "files": {"index.html": {"content": "<p>2", "encoding": "utf8"}},
    }))
    .unwrap();
    validate(req).unwrap()
}

#[test]
fn the_version_that_accepts_a_candidate_marks_it_and_names_it() {
    let (_dir, st) = store();
    let aid = artifact(&st);
    st.propose_candidate(DAEMON, new_candidate(&aid, "c1", 1))
        .unwrap();
    st.propose_candidate(DAEMON, new_candidate(&aid, "c2", 1))
        .unwrap();
    let before = last_seq(&st);
    let mut p = next("accepted", 1);
    p.candidate = Some("c1".into());
    let (_, v) = st.publish_version(DAEMON, &aid, p, None).unwrap();
    assert_eq!(v.n, 2);
    let c1 = st.candidate("c1").unwrap().unwrap();
    assert_eq!(c1.state, CandidateState::Published);
    assert_eq!(c1.version_n, Some(2));
    let ev = events(&st, before);
    let publish = ev.iter().find(|(k, _)| k == "version.publish").unwrap();
    assert_eq!(publish.1["candidate"], "c1");
    assert_eq!(publish.1["n"], 2);
    // A candidate is accepted once: a second version naming it is a
    // conflict, and nothing of it is recorded.
    let mut again = next("again", 2);
    again.candidate = Some("c1".into());
    assert!(matches!(
        st.publish_version(DAEMON, &aid, again, None).unwrap_err(),
        CoreError::Conflict { .. }
    ));
    assert_eq!(st.get_artifact(&aid).unwrap().unwrap().current_version, 2);
    // The other, on the old base, is still checking: its acceptance finds
    // the base moved.
    let mut late = next("late", 1);
    late.candidate = Some("c2".into());
    assert!(matches!(
        st.publish_version(DAEMON, &aid, late, None).unwrap_err(),
        CoreError::Conflict { current: 2 }
    ));
    assert_eq!(
        st.candidate("c2").unwrap().unwrap().state,
        CandidateState::Checking
    );
}
