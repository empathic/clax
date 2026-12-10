use super::*;
use crate::test_util::{DAEMON, store};
use clax_core::publish::{PublishRequest, validate};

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

#[test]
fn an_acceptance_needs_an_inconclusive_result_and_is_recorded_with_its_author() {
    let (_d, st) = store();
    let id = artifact(&st);
    let (undecided, failed, passed, unrun) = (hash('a'), hash('b'), hash('c'), hash('d'));
    for (h, status) in [
        (&undecided, TestStatus::Inconclusive),
        (&failed, TestStatus::Failed),
        (&passed, TestStatus::Passed),
    ] {
        st.keep_pack_test_result(h, "1.0", BUILD, status, &json!({}), KEEP)
            .unwrap();
    }
    for h in [&failed, &passed, &unrun] {
        let e = st
            .accept_pack_tests(DAEMON, &id, h, BUILD, "owner")
            .unwrap_err();
        assert!(
            matches!(
                e,
                CoreError::Invalid {
                    code: CODE_NOT_INCONCLUSIVE,
                    ..
                }
            ),
            "{h}: {e:?}"
        );
        assert!(!st.pack_tests_accepted(&id, h, BUILD).unwrap());
    }
    assert!(matches!(
        st.accept_pack_tests(DAEMON, &id, &undecided, BUILD, ""),
        Err(CoreError::Invalid {
            code: "invalid_args",
            ..
        })
    ));
    assert!(!st.pack_tests_accepted(&id, &undecided, BUILD).unwrap());
    let a = st
        .accept_pack_tests(DAEMON, &id, &undecided, BUILD, "person:p_ana")
        .unwrap();
    assert_eq!(
        (a.hash.as_str(), a.build.as_str(), a.by.as_str()),
        (undecided.as_str(), BUILD, "person:p_ana")
    );
    assert!(st.pack_tests_accepted(&id, &undecided, BUILD).unwrap());
    // For this clax and this build only.
    assert!(
        !st.pack_tests_accepted(&id, &undecided, "0.7.2+lib.1+quickjs")
            .unwrap()
    );
    let other = artifact(&st);
    assert!(!st.pack_tests_accepted(&other, &undecided, BUILD).unwrap());
    // Recorded with its author.
    let rec = st
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.kind == "artifact.update")
        .unwrap();
    let body: Value = serde_json::from_str(&rec.body).unwrap();
    assert_eq!(
        body["fields"]["pack_tests"],
        json!({"hash": undecided, "build": BUILD, "accept": true, "by": "person:p_ana"})
    );
    // An unknown artifact accepts nothing.
    let gone = ArtifactId::parse("abcdefghjkmn").unwrap();
    assert!(matches!(
        st.accept_pack_tests(DAEMON, &gone, &undecided, BUILD, "owner"),
        Err(CoreError::NotFound)
    ));
}

#[test]
fn deleting_the_artifact_removes_its_acceptances_and_keeps_the_results() {
    let (_d, st) = store();
    let id = artifact(&st);
    let h = hash('a');
    st.keep_pack_test_result(&h, "1.0", BUILD, TestStatus::Inconclusive, &json!({}), KEEP)
        .unwrap();
    st.accept_pack_tests(DAEMON, &id, &h, BUILD, "owner")
        .unwrap();
    st.delete_artifact(DAEMON, &id).unwrap();
    assert!(!st.pack_tests_accepted(&id, &h, BUILD).unwrap());
    assert!(matches!(
        st.accept_pack_tests(DAEMON, &id, &h, BUILD, "owner"),
        Err(CoreError::NotFound)
    ));
    assert!(st.pack_test_result(&h, "1.0", BUILD).unwrap().is_some());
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

/// A fork of a clax whose hash was accepted carries the acceptance, by its
/// original accepter, `via` fork, audited; an app carries its draft's.
#[test]
fn a_fork_and_a_drafts_app_carry_an_acceptance() {
    let (_d, st) = store();
    let app = artifact(&st);
    let fork = artifact(&st);
    let h = hash('a');
    st.keep_pack_test_result(&h, "1.0", BUILD, TestStatus::Inconclusive, &json!({}), KEEP)
        .unwrap();
    st.accept_pack_tests(DAEMON, &app, &h, BUILD, "person:p_ana")
        .unwrap();
    assert!(!st.pack_tests_accepted_for(&fork, None, &h, BUILD).unwrap());
    assert!(
        st.pack_tests_accepted_for(&fork, Some(&app), &h, BUILD)
            .unwrap()
    );
    let packs = [clax_core::packs::VersionPack {
        name: "board".into(),
        hash: h.clone(),
        clax_pack: "1.0".into(),
        data: 1,
    }];
    st.with_tx(|tx| carry_in(&st, tx, DAEMON, &fork, &packs, Some(&app)))
        .unwrap();
    assert!(st.pack_tests_accepted(&fork, &h, BUILD).unwrap());
    let (by, via): (String, String) = st
        .with_read(|c| {
            Ok(c.query_row(
                "SELECT by, via FROM pack_test_acceptances WHERE artifact_id = ?1",
                [fork.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!((by.as_str(), via.as_str()), ("person:p_ana", "fork"));
    let rec = st
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.kind == "artifact.update")
        .unwrap();
    let body: Value = serde_json::from_str(&rec.body).unwrap();
    assert_eq!(body["fields"]["pack_tests"]["via"], "fork");
    assert_eq!(body["fields"]["pack_tests"]["from"], app.as_str());
    // A draft of an app: its acceptance holds for the app, and the app's
    // version carries it.
    let other = artifact(&st);
    let h2 = hash('b');
    st.keep_pack_test_result(
        &h2,
        "1.0",
        BUILD,
        TestStatus::Inconclusive,
        &json!({}),
        KEEP,
    )
    .unwrap();
    let draft = artifact(&st);
    st.with_tx(|tx| {
        tx.execute(
            "UPDATE artifacts SET draft_of = ?1 WHERE id = ?2",
            rusqlite::params![other.as_str(), draft.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    st.accept_pack_tests(DAEMON, &draft, &h2, BUILD, "owner")
        .unwrap();
    assert!(
        st.pack_tests_accepted_for(&other, None, &h2, BUILD)
            .unwrap()
    );
    let packs = [clax_core::packs::VersionPack {
        hash: h2.clone(),
        ..packs[0].clone()
    }];
    st.with_tx(|tx| carry_in(&st, tx, DAEMON, &other, &packs, None))
        .unwrap();
    assert!(st.pack_tests_accepted(&other, &h2, BUILD).unwrap());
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
