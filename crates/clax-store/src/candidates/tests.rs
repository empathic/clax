use super::*;
use crate::test_util::{DAEMON, store};
use clax_core::publish::{PublishRequest, validate};
use serde_json::json;
use std::sync::Mutex;

/// A check registered as `fake`: due on every proposal holding
/// `verdict.txt`, it decides what that file says (`pass`, `fail`, anything
/// else inconclusive), reading it from the proposal; each run costs one
/// unit of `cost_line` when that is set.
struct Fake {
    cost_line: Option<&'static str>,
    ran: Mutex<Vec<String>>,
}

impl Fake {
    fn new() -> Arc<Fake> {
        Arc::new(Fake {
            cost_line: None,
            ran: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait::async_trait]
impl Checker for Fake {
    fn registrant(&self) -> &str {
        "fake"
    }

    async fn due(&self, p: &Proposal<'_>) -> Result<Vec<Due>> {
        Ok(if p.files.contains_key("verdict.txt") {
            vec![Due {
                what: "verdict".into(),
                detail: json!({"base": p.base}),
            }]
        } else {
            Vec::new()
        })
    }

    async fn run(
        &self,
        p: &Proposal<'_>,
        what: &str,
        detail: &Value,
        _started: chrono::DateTime<chrono::Utc>,
    ) -> Result<Decided> {
        self.ran.lock().unwrap().push(what.to_string());
        let said = p.reader.read("verdict.txt").await?.unwrap_or_default();
        let outcome = match said.as_slice() {
            b"pass" => Outcome::Passed,
            b"fail" => Outcome::Failed,
            _ => Outcome::Inconclusive,
        };
        Ok(Decided {
            outcome,
            detail: json!({"read": String::from_utf8_lossy(&said), "was": detail}),
            cost: self
                .cost_line
                .map(|line| {
                    vec![Cost {
                        line: line.into(),
                        qty: 1_000_000,
                    }]
                })
                .unwrap_or_default(),
        })
    }
}

fn artifact(st: &Store) -> ArtifactId {
    let req: PublishRequest = serde_json::from_value(json!({
        "contract": "clax@1.0", "title": "Board",
        "files": {"index.html": {"content": "<p>1", "encoding": "utf8"}},
    }))
    .unwrap();
    let made = st
        .create_artifact(DAEMON, validate(req).unwrap(), None)
        .unwrap();
    ArtifactId::parse(&made.0.id).unwrap()
}

/// A publish over `base` of a page and, when given, `verdict.txt`.
fn publish(base: u32, page: &str, verdict: Option<&str>) -> ValidatedPublish {
    let mut files = json!({"index.html": {"content": page, "encoding": "utf8"}});
    if let Some(v) = verdict {
        files["verdict.txt"] = json!({"content": v, "encoding": "utf8"});
    }
    let req: PublishRequest =
        serde_json::from_value(json!({"if_version": base, "files": files})).unwrap();
    validate(req).unwrap()
}

fn propose(st: &Store, aid: &ArtifactId, p: ValidatedPublish) -> Result<Proposed> {
    st.block_on(st.propose_version_async(DAEMON, aid, p, None))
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

fn code_of(e: &CoreError) -> &str {
    match e {
        CoreError::Invalid { code, .. } => code,
        _ => "",
    }
}

fn kinds(evs: &[(String, Value)]) -> Vec<&str> {
    evs.iter().map(|(k, _)| k.as_str()).collect()
}

#[test]
fn with_no_check_registered_a_proposal_is_a_publish_and_records_no_candidate() {
    let (_d, st) = store();
    let aid = artifact(&st);
    let seq = last_seq(&st);
    let Proposed::Published(a, v) = propose(&st, &aid, publish(1, "<p>2", Some("fail"))).unwrap()
    else {
        panic!("published at once");
    };
    assert_eq!((a.current_version, v.n), (2, 2));
    assert_eq!(kinds(&events(&st, seq)), ["version.publish"]);
    assert!(events(&st, seq)[0].1.get("candidate").is_none());
    assert!(st.candidates_of(&aid).unwrap().is_empty());
}

#[test]
fn a_proposal_no_check_is_due_on_is_published_at_once() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let aid = artifact(&st);
    let seq = last_seq(&st);
    let Proposed::Published(_, v) = propose(&st, &aid, publish(1, "<p>2", None)).unwrap() else {
        panic!("published at once");
    };
    assert_eq!(v.n, 2);
    assert_eq!(kinds(&events(&st, seq)), ["version.publish"]);
    assert!(st.candidates_of(&aid).unwrap().is_empty());
}

#[test]
fn a_candidate_whose_checks_pass_becomes_the_next_version_naming_it() {
    let (_d, st) = store();
    let fake = Fake::new();
    st.register_check(fake.clone());
    let aid = artifact(&st);
    let seq = last_seq(&st);
    // No runner: settled in the call.
    let Proposed::Published(a, v) = propose(&st, &aid, publish(1, "<p>2", Some("pass"))).unwrap()
    else {
        panic!("published once its check passed");
    };
    assert_eq!((a.current_version, v.n), (2, 2));
    assert_eq!(*fake.ran.lock().unwrap(), ["verdict"]);
    let cand = &st.candidates_of(&aid).unwrap()[0];
    assert_eq!(
        (cand.state, cand.version_n, cand.base),
        (CandidateState::Published, Some(2), 1)
    );
    let checks = st.candidate_checks(&cand.id).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        (checks[0].name.as_str(), checks[0].state),
        ("fake:verdict", CheckState::Passed)
    );
    assert_eq!(checks[0].detail["read"], "pass");
    assert_eq!(checks[0].cost.as_ref().unwrap().credits_milli, 0);
    let evs = events(&st, seq);
    assert_eq!(
        kinds(&evs),
        [
            "version.propose",
            "check.start",
            "check.result",
            "version.publish"
        ]
    );
    assert_eq!(evs[0].1["candidate"], cand.id.as_str());
    assert_eq!(evs[0].1["base"], 1);
    assert_eq!(evs[1].1["name"], "fake:verdict");
    assert_eq!(evs[1].1["detail"], json!({"base": 1}));
    assert_eq!(evs[2].1["outcome"], "passed");
    assert!(evs[2].1.get("pack").is_none());
    assert_eq!(evs[3].1["candidate"], cand.id.as_str());
    assert_eq!(evs[3].1["n"], 2);
    // Its branch went with its acceptance; the version holds its files.
    assert_eq!(
        st.block_on(st.content().read_branch_file(&aid, &cand.id, "index.html"))
            .unwrap(),
        None
    );
    assert_eq!(
        st.block_on(st.read_file_async(&aid, 2, "index.html"))
            .unwrap()
            .unwrap()
            .0,
        b"<p>2"
    );
}

#[test]
fn a_failed_or_inconclusive_check_refuses_the_candidate_and_the_base_stays() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let aid = artifact(&st);
    for (verdict, code) in [
        ("fail", REASON_CHECK_FAILED),
        ("unsure", REASON_CHECK_INCONCLUSIVE),
    ] {
        let seq = last_seq(&st);
        let e = propose(&st, &aid, publish(1, "<p>2", Some(verdict))).unwrap_err();
        assert_eq!(code_of(&e), code, "{verdict}: {e}");
        assert!(e.to_string().contains("fake:verdict"), "{e}");
        assert_eq!(
            st.get_artifact(&aid).unwrap().unwrap().current_version,
            1,
            "{verdict}"
        );
        let evs = events(&st, seq);
        assert_eq!(
            kinds(&evs),
            [
                "version.propose",
                "check.start",
                "check.result",
                "version.refuse"
            ]
        );
        assert_eq!(evs[3].1["reason"], code);
        assert_eq!(evs[3].1["failed"], json!(["fake:verdict"]));
        let cand = &st.candidates_of(&aid).unwrap()[0];
        assert_eq!(cand.state, CandidateState::Refused);
        // Its files are kept while it is, read only through its branch.
        assert_eq!(
            st.block_on(st.content().read_branch_file(&aid, &cand.id, "index.html"))
                .unwrap()
                .unwrap(),
            b"<p>2"
        );
    }
}

#[test]
fn a_candidate_overtaken_at_acceptance_is_refused_a_conflict() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let handed = Arc::new(Mutex::new(Vec::new()));
    let h = handed.clone();
    st.set_candidate_runner(Arc::new(move |_: &ArtifactId, id: &str| {
        h.lock().unwrap().push(id.to_string());
    }));
    let aid = artifact(&st);
    let Proposed::Checking(cand, checks) =
        propose(&st, &aid, publish(1, "<p>2", Some("pass"))).unwrap()
    else {
        panic!("checking");
    };
    assert_eq!(*handed.lock().unwrap(), std::slice::from_ref(&cand.id));
    assert_eq!(checks[0].state, CheckState::Pending);
    // Another update with nothing to check lands first.
    let Proposed::Published(_, v) = propose(&st, &aid, publish(1, "<p>other", None)).unwrap()
    else {
        panic!("published at once");
    };
    assert_eq!(v.n, 2);
    let settled = st
        .block_on(st.settle_candidate_async(DAEMON, &cand.id, &|_| {}, &plain_failure))
        .unwrap();
    let Settled::Refused(c) = settled else {
        panic!("refused");
    };
    assert_eq!(c.reason.as_deref(), Some(REASON_CONFLICT));
    assert_eq!(c.detail.as_ref().unwrap()["current"], 2);
    assert!(matches!(
        refusal_error(&c),
        CoreError::Conflict { current: 2 }
    ));
    // Nothing ran for it: its base had moved.
    assert_eq!(
        st.candidate_checks(&c.id).unwrap()[0].state,
        CheckState::Pending
    );
}

#[test]
fn a_candidate_whose_branch_changed_is_refused_candidate_changed() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    st.set_candidate_runner(Arc::new(|_: &ArtifactId, _: &str| {}));
    let aid = artifact(&st);
    let Proposed::Checking(cand, _) = propose(&st, &aid, publish(1, "<p>2", Some("pass"))).unwrap()
    else {
        panic!("checking");
    };
    // The branch rewritten under the same name with another page.
    st.block_on(st.content().drop_branch(&aid, &cand.id))
        .unwrap();
    let other = b"<p>not proposed";
    let write = VersionWrite {
        carry: vec![],
        put: vec![
            NewFile {
                path: "index.html",
                bytes: other,
                content_type: "text/html",
            },
            NewFile {
                path: "verdict.txt",
                bytes: b"pass",
                content_type: "text/plain",
            },
        ],
        ..Default::default()
    };
    st.block_on(st.content().write_branch(&aid, &cand.id, 1, &write))
        .unwrap();
    let Settled::Refused(c) = st
        .block_on(st.settle_candidate_async(DAEMON, &cand.id, &|_| {}, &plain_failure))
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(c.reason.as_deref(), Some(REASON_CHANGED));
    assert_eq!(st.get_artifact(&aid).unwrap().unwrap().current_version, 1);
}

#[test]
fn a_check_is_charged_to_the_person_the_proposal_is_for() {
    let (_d, st) = store();
    st.register_check(Arc::new(Fake {
        cost_line: Some(crate::credits::LINE_SCRIPT_COMPUTE),
        ran: Mutex::new(Vec::new()),
    }));
    let aid = artifact(&st);
    let mut p = publish(1, "<p>2", Some("pass"));
    p.person = Some(crate::roles::OWNER.into());
    let Proposed::Published(..) = propose(&st, &aid, p).unwrap() else {
        panic!("published");
    };
    let cand = &st.candidates_of(&aid).unwrap()[0];
    assert_eq!(cand.person.as_deref(), Some(crate::roles::OWNER));
    let check = &st.candidate_checks(&cand.id).unwrap()[0];
    let cost = check.cost.as_ref().unwrap();
    assert_eq!(cost.charged.as_deref(), Some(crate::roles::OWNER));
    assert_eq!(cost.lines[0].line, crate::credits::LINE_SCRIPT_COMPUTE);
    let rows = st.usage_rows(crate::roles::OWNER, st.now_utc()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].credits_milli, cost.credits_milli);
}

#[test]
fn a_check_whose_registrant_is_gone_refuses_its_candidate() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    st.set_candidate_runner(Arc::new(|_: &ArtifactId, _: &str| {}));
    let aid = artifact(&st);
    let Proposed::Checking(cand, _) = propose(&st, &aid, publish(1, "<p>2", Some("pass"))).unwrap()
    else {
        panic!("checking");
    };
    st.checks.write().unwrap().clear();
    let Settled::Refused(c) = st
        .block_on(st.settle_candidate_async(DAEMON, &cand.id, &|_| {}, &plain_failure))
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(c.reason.as_deref(), Some(REASON_CHECK_UNAVAILABLE));
}

#[test]
fn a_refused_candidates_files_are_dropped_after_their_keep_and_its_row_stays() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let aid = artifact(&st);
    propose(&st, &aid, publish(1, "<p>2", Some("fail"))).unwrap_err();
    let cand = st.candidates_of(&aid).unwrap().remove(0);
    let keep = chrono::Duration::from_std(crate::bot_runs::BOT_DRAFT_KEEP).unwrap();
    let after = clax_core::time::stamp(st.now_utc() + keep);
    assert!(
        st.drop_refused_candidates(&clax_core::time::stamp(st.now_utc() - keep))
            .unwrap()
            .is_empty()
    );
    let dropped = st.drop_refused_candidates(&after).unwrap();
    assert_eq!(dropped, [(aid.to_string(), cand.id.clone())]);
    let kept = st.candidate(&cand.id).unwrap().unwrap();
    assert!(kept.files_dropped_at.is_some());
    assert_eq!(kept.detail, None);
    assert_eq!(kept.reason.as_deref(), Some(REASON_CHECK_FAILED));
    let (page, next) = st.candidates_page(&aid, None, 10, true).unwrap();
    assert!(page.is_empty() && next.is_none());
}

#[test]
fn a_restore_with_a_check_due_is_proposed_and_its_version_names_the_candidate() {
    let (_d, st) = store();
    let aid = artifact(&st);
    st.publish_version(DAEMON, &aid, publish(1, "<p>2", Some("pass")), None)
        .unwrap();
    st.publish_version(DAEMON, &aid, publish(2, "<p>3", None), None)
        .unwrap();
    st.register_check(Fake::new());
    let seq = last_seq(&st);
    let Proposed::Published(_, v) = st
        .block_on(st.propose_restore_async(DAEMON, &aid, 2, 3, None, RestoreDeclaration::default()))
        .unwrap()
    else {
        panic!("published");
    };
    assert_eq!(v.n, 4);
    let evs = events(&st, seq);
    assert_eq!(kinds(&evs).first(), Some(&"version.propose"));
    let publish = evs.iter().find(|(k, _)| k == "version.publish").unwrap();
    assert!(publish.1.get("candidate").is_some());
}

/// A publish over `base` of `index.html` and `verdict.txt`, with the
/// request's other fields `extra` (`capabilities`, `contract`).
fn publish_declaring(base: u32, verdict: &str, extra: Value) -> ValidatedPublish {
    let mut req = json!({"if_version": base, "files": {
        "index.html": {"content": "<p>2", "encoding": "utf8"},
        "verdict.txt": {"content": verdict, "encoding": "utf8"},
    }});
    req.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    validate(serde_json::from_value(req).unwrap()).unwrap()
}

#[test]
fn a_candidate_keeps_and_publishes_the_clax_json_its_root_is_written_into() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let aid = artifact(&st);
    // `capabilities` alone renders a clax.json naming no root: the root in
    // force, version 1's, is written into it before any check sees it.
    let p = publish_declaring(1, "pass", json!({"capabilities": {}}));
    let Proposed::Published(a, v) = propose(&st, &aid, p).unwrap() else {
        panic!("published once its check passed");
    };
    assert_eq!(v.n, 2);
    let cand = &st.candidates_of(&aid).unwrap()[0];
    assert_eq!(cand.version_n, Some(2));
    let kept = st
        .block_on(
            st.content
                .read_file(&aid, 2, clax_core::manifest::MANIFEST_PATH),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        cand.files[clax_core::manifest::MANIFEST_PATH]
            .sha256
            .as_deref(),
        Some(sha256_hex(&kept).as_str())
    );
    let root = st.block_on(st.version_root(&aid, 2)).unwrap();
    assert_eq!(
        root.map(clax_core::contract::root_wire).as_deref(),
        Some("clax@1.0")
    );
    assert_eq!(a.contract_version, "clax@1.0");
}

#[test]
fn a_publish_naming_no_root_over_a_legacy_version_is_proposed_under_the_legacy_root() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    let aid = artifact(&st);
    st.make_legacy_for_test(&aid, 1);
    let Proposed::Published(a, v) = propose(&st, &aid, publish(1, "<p>2", Some("pass"))).unwrap()
    else {
        panic!("published once its check passed");
    };
    assert_eq!(v.n, 2);
    let root = st.block_on(st.version_root(&aid, 2)).unwrap();
    assert_eq!(
        root.map(clax_core::contract::root_wire).as_deref(),
        Some("claude@0.3")
    );
    assert_eq!(a.contract_version, clax_core::model::LEGACY_CONTRACT);
}

#[test]
fn a_proposed_restore_of_a_legacy_version_keeps_its_legacy_root() {
    let (_d, st) = store();
    let aid = artifact(&st);
    st.publish_version(DAEMON, &aid, publish(1, "<p>2", Some("pass")), None)
        .unwrap();
    st.make_legacy_for_test(&aid, 2);
    let p = publish_declaring(2, "pass", json!({"contract": "clax@1.0"}));
    st.publish_version(DAEMON, &aid, p, None).unwrap();
    assert_eq!(
        st.get_artifact(&aid).unwrap().unwrap().contract_version,
        "clax@1.0"
    );
    st.register_check(Fake::new());
    let Proposed::Published(a, v) = st
        .block_on(st.propose_restore_async(DAEMON, &aid, 2, 3, None, RestoreDeclaration::default()))
        .unwrap()
    else {
        panic!("published");
    };
    assert_eq!(v.n, 4);
    assert_eq!(st.candidates_of(&aid).unwrap()[0].version_n, Some(4));
    assert_eq!(st.block_on(st.version_root(&aid, 4)).unwrap(), None);
    assert_eq!(a.contract_version, clax_core::model::LEGACY_CONTRACT);
}

/// A ClaxBot run on `aid`, held by a driver in its first step, a script.
fn run_in_a_script(st: &Store, aid: &ArtifactId) -> crate::bot_runs::Run {
    use crate::bot_runs::{DriverId, NewRun, RequestKind, StepKind};
    let ctx = AuditCtx {
        actor: clax_core::audit::Actor::Bot {
            on_behalf_of: crate::roles::OWNER.into(),
        },
        ..DAEMON.clone()
    };
    let run = st
        .create_run(
            &ctx,
            NewRun {
                artifact_id: aid.to_string(),
                person: crate::roles::OWNER.into(),
                request: RequestKind::Thread,
                thread_ids: vec!["t1".into()],
                model: "claude-sonnet-5-5".into(),
                key_source: crate::credits::KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let d = DriverId::named("d1");
    st.claim_run(&run.id, &d, 60).unwrap().unwrap();
    st.begin_step(&run.id, &d, 1, StepKind::Script).unwrap();
    st.run(&run.id).unwrap().unwrap()
}

fn publish_call(run: &crate::bot_runs::Run) -> crate::bot_runs::CallEntry {
    crate::bot_runs::CallEntry {
        run_id: run.id.clone(),
        step_n: 1,
        seq: 0,
        attempt: 1,
        op: "draft.publish".into(),
        args_hash: "h".into(),
        ok: true,
        result: Value::Null,
    }
}

#[test]
fn a_bot_publish_a_check_is_due_on_waits_and_its_settling_answers_the_call() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    st.set_candidate_runner(Arc::new(|_: &ArtifactId, _: &str| {}));
    let aid = artifact(&st);
    let run = run_in_a_script(&st, &aid);
    let entry = publish_call(&run);
    let unguarded = |_: &crate::bot_runs::Tx<'_>| Ok(());
    let proposed = st
        .block_on(st.propose_version_journaled(
            DAEMON,
            &aid,
            publish(1, "<p>2", Some("pass")),
            None,
            &entry,
            &unguarded,
        ))
        .unwrap();
    let BotProposed::Checking(cand) = proposed else {
        panic!("the call waits on its candidate");
    };
    assert_eq!(cand.bot_run.as_deref(), Some(run.id.as_str()));
    assert!(
        st.journaled(&entry).unwrap().is_none(),
        "nothing journaled yet"
    );
    // The step made again finds the candidate of its place and waits
    // again, proposing nothing.
    let again = st
        .block_on(st.propose_version_journaled(
            DAEMON,
            &aid,
            publish(1, "<p>2", Some("pass")),
            None,
            &entry,
            &unguarded,
        ))
        .unwrap();
    assert!(matches!(again, BotProposed::Checking(_)));
    assert_eq!(st.candidates_of(&aid).unwrap().len(), 1);
    let Settled::Published(made) = st
        .block_on(st.settle_candidate_async(DAEMON, &cand.id, &|_| {}, &plain_failure))
        .unwrap()
    else {
        panic!("published");
    };
    assert_eq!(made.2.n, 2);
    assert_eq!(
        st.journaled(&entry).unwrap().unwrap().value(),
        &json!({"version": 2})
    );
}

#[test]
fn a_refused_bot_candidate_answers_its_call_with_the_refusal() {
    let (_d, st) = store();
    st.register_check(Fake::new());
    st.set_candidate_runner(Arc::new(|_: &ArtifactId, _: &str| {}));
    let aid = artifact(&st);
    let run = run_in_a_script(&st, &aid);
    let entry = publish_call(&run);
    let unguarded = |_: &crate::bot_runs::Tx<'_>| Ok(());
    let BotProposed::Checking(cand) = st
        .block_on(st.propose_version_journaled(
            DAEMON,
            &aid,
            publish(1, "<p>2", Some("fail")),
            None,
            &entry,
            &unguarded,
        ))
        .unwrap()
    else {
        panic!("checking");
    };
    st.block_on(st.settle_candidate_async(DAEMON, &cand.id, &|_| {}, &plain_failure))
        .unwrap();
    let answer = st.with_read(|c| crate::bot_runs::journal_holds(c, &run.id, 1, 0));
    assert!(answer.unwrap(), "the call's place is answered");
    // The step made again is answered from the journal: nothing is
    // proposed again.
    let again = st.block_on(st.propose_version_journaled(
        DAEMON,
        &aid,
        publish(1, "<p>2", Some("fail")),
        None,
        &entry,
        &unguarded,
    ));
    assert!(!matches!(again, Ok(BotProposed::Checking(_))), "{again:?}");
    assert_eq!(st.candidates_of(&aid).unwrap().len(), 1);
    assert_eq!(st.get_artifact(&aid).unwrap().unwrap().current_version, 1);
}
