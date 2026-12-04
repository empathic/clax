use super::*;
use crate::test_util::{DAEMON, store};
use clax_core::ArtifactId;
use clax_core::publish::{PublishRequest, validate};
use serde_json::json;

fn hash(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

const BUILD: &str = "0.7.1+lib.1+quickjs";

/// The results kept beside those versions reference, in these tests.
const KEEP: usize = 4;

/// A new artifact of one page.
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

#[test]
fn a_decided_result_is_kept_and_an_inconclusive_one_is_replaced() {
    let (_d, st) = store();
    let h = hash('a');
    assert_eq!(st.pack_test_result(&h, "1.0", BUILD).unwrap(), None);
    let undecided = json!({"cases": [{"name": "slow", "status": "inconclusive"}]});
    let kept = st
        .keep_pack_test_result(&h, "1.0", BUILD, TestStatus::Inconclusive, &undecided, KEEP)
        .unwrap();
    assert_eq!(
        (kept.status, &kept.report),
        (TestStatus::Inconclusive, &undecided)
    );
    // An inconclusive result is replaced by the next run's.
    let failed = json!({"cases": [{"name": "slow", "status": "failed"}]});
    let kept = st
        .keep_pack_test_result(&h, "1.0", BUILD, TestStatus::Failed, &failed, KEEP)
        .unwrap();
    assert_eq!((kept.status, &kept.report), (TestStatus::Failed, &failed));
    // A failed one never is.
    let kept = st
        .keep_pack_test_result(&h, "1.0", BUILD, TestStatus::Passed, &json!({}), KEEP)
        .unwrap();
    assert_eq!((kept.status, &kept.report), (TestStatus::Failed, &failed));
    assert_eq!(st.pack_test_result(&h, "1.0", BUILD).unwrap(), Some(kept));
    // Nor a passed one.
    let p = hash('b');
    st.keep_pack_test_result(&p, "1.0", BUILD, TestStatus::Passed, &json!({}), KEEP)
        .unwrap();
    let kept = st
        .keep_pack_test_result(&p, "1.0", BUILD, TestStatus::Failed, &failed, KEEP)
        .unwrap();
    assert_eq!(kept.status, TestStatus::Passed);
    // Another build, or another API version, is another result.
    assert_eq!(
        st.pack_test_result(&h, "1.0", "0.7.2+lib.1+quickjs")
            .unwrap(),
        None
    );
    assert_eq!(st.pack_test_result(&h, "1.1", BUILD).unwrap(), None);
}

/// Refused publishes of ever new bytes keep at most `keep_others` results;
/// a result a version references on the build is kept whatever its age,
/// and other builds' results count among the others.
#[test]
fn unreferenced_results_are_pruned_to_the_newest_and_referenced_ones_kept() {
    let (_d, st) = store();
    let id = artifact(&st);
    let referenced = hash('0');
    st.with_tx(|tx| {
        tx.execute(
            "INSERT INTO pack_versions (artifact_id, version_n, name, hash, clax_pack, data)
             VALUES (?1, 1, 'board', ?2, '1.0', 1)",
            rusqlite::params![id.as_str(), referenced],
        )?;
        Ok(())
    })
    .unwrap();
    st.keep_pack_test_result(
        &referenced,
        "1.0",
        BUILD,
        TestStatus::Passed,
        &json!({}),
        KEEP,
    )
    .unwrap();
    st.keep_pack_test_result(
        &hash('1'),
        "1.0",
        "older",
        TestStatus::Passed,
        &json!({}),
        KEEP,
    )
    .unwrap();
    for c in "abcdefghij".chars() {
        st.keep_pack_test_result(&hash(c), "1.0", BUILD, TestStatus::Failed, &json!({}), KEEP)
            .unwrap();
        let rows: i64 = st
            .with_read(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM pack_test_results", [], |r| r.get(0))?)
            })
            .unwrap();
        assert!(rows <= KEEP as i64 + 1, "{rows}");
    }
    assert!(
        st.pack_test_result(&referenced, "1.0", BUILD)
            .unwrap()
            .is_some()
    );
    assert!(
        st.pack_test_result(&hash('j'), "1.0", BUILD)
            .unwrap()
            .is_some()
    );
    assert!(
        st.pack_test_result(&hash('a'), "1.0", BUILD)
            .unwrap()
            .is_none()
    );
    assert!(
        st.pack_test_result(&hash('1'), "1.0", "older")
            .unwrap()
            .is_none()
    );
}

/// Results kept at one instant are pruned in the order they were kept, not
/// by their shared `ran_at`; a replaced result counts as kept again.
#[test]
fn results_kept_at_one_instant_are_pruned_in_the_order_they_were_kept() {
    let clock = std::sync::Arc::new(clax_core::working::ManualClock::at("2026-12-01T10:00:00Z"));
    let (_d, st) = crate::test_util::store_with_clock(clock);
    let keep = |h: &str, status: TestStatus| {
        st.keep_pack_test_result(h, "1.0", BUILD, status, &json!({}), KEEP)
            .unwrap();
    };
    let chars: Vec<char> = "abcdefghijklmnop".chars().collect();
    for c in &chars {
        keep(&hash(*c), TestStatus::Inconclusive);
    }
    let held = |c: char| {
        st.pack_test_result(&hash(c), "1.0", BUILD)
            .unwrap()
            .is_some()
    };
    let kept: Vec<char> = chars.iter().copied().filter(|c| held(*c)).collect();
    assert_eq!(kept, ['m', 'n', 'o', 'p'], "the newest KEEP, every time");
    // Replacing the oldest kept result makes it the newest: the next new
    // one prunes the oldest of the others.
    keep(&hash('m'), TestStatus::Failed);
    keep(&hash('q'), TestStatus::Failed);
    let kept: Vec<char> = "mnopq".chars().filter(|c| held(*c)).collect();
    assert_eq!(kept, ['m', 'o', 'p', 'q']);
}

/// A suite's compute is charged on its pack's tests line: to a person
/// outside any run, or to a ClaxBot run on its step and in its credits.
#[test]
fn a_suite_is_charged_to_its_person_or_its_run() {
    use crate::credits::{KeySource, tests_line};
    use crate::roles::OWNER;
    let (_d, st) = store();
    let usage = [Metered::new(tests_line("board"), 128_000, KeySource::Own)];
    let credits = st
        .charge_pack_tests(&Payer::Person("p_ana".into()), &usage)
        .unwrap();
    assert!(credits > 0, "{credits}");
    let rows = st.usage_rows("p_ana", st.now_utc()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].line.as_str(),
            rows[0].qty,
            rows[0].run_id.as_deref()
        ),
        ("tests.compute.board", 128_000, None)
    );
    assert_eq!(rows[0].credits_milli, credits);
    let aid = crate::test_util::artifact(&st, None).to_string();
    let run = st
        .create_run(
            DAEMON,
            crate::bot_runs::NewRun {
                artifact_id: aid,
                person: OWNER.into(),
                request: crate::bot_runs::RequestKind::Thread,
                thread_ids: vec![],
                model: "claude-opus-5-5".into(),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let payer = Payer::Run {
        person: OWNER.into(),
        run: run.id.clone(),
        step: 2,
    };
    let charged = st.charge_pack_tests(&payer, &usage).unwrap();
    let rows = st.usage_of_run(&run.id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].person.as_str(),
            rows[0].step_n,
            rows[0].line.as_str()
        ),
        (OWNER, Some(2), "tests.compute.board")
    );
    let after = st.run(&run.id).unwrap().unwrap();
    assert_eq!(after.credits_milli, run.credits_milli + charged);
}

/// A suite's charge and its kept result are one transaction: kept with
/// its charge, or, when the charge is refused, neither.
#[test]
fn a_suite_is_charged_and_kept_together_or_not_at_all() {
    use crate::credits::{KeySource, tests_line};
    let (_d, st) = store();
    let payer = Payer::Person("p_ana".into());
    let h = hash('c');
    let refused = [Metered::new("no.such.line", 128_000, KeySource::Own)];
    assert!(
        st.charge_and_keep_pack_test_result(
            &payer,
            &refused,
            &h,
            "1.0",
            BUILD,
            TestStatus::Passed,
            &json!({}),
            KEEP
        )
        .is_err()
    );
    assert_eq!(st.pack_test_result(&h, "1.0", BUILD).unwrap(), None);
    assert!(st.usage_rows("p_ana", st.now_utc()).unwrap().is_empty());
    let usage = [Metered::new(tests_line("board"), 128_000, KeySource::Own)];
    let (credits, kept) = st
        .charge_and_keep_pack_test_result(
            &payer,
            &usage,
            &h,
            "1.0",
            BUILD,
            TestStatus::Passed,
            &json!({}),
            KEEP,
        )
        .unwrap();
    assert!(credits > 0);
    assert_eq!(kept.status, TestStatus::Passed);
    assert_eq!(st.usage_rows("p_ana", st.now_utc()).unwrap().len(), 1);
}
