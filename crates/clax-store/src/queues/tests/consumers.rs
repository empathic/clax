//! A queue's consumers: what each is offered, its leases, sends, and what
//! its writes record.

use super::{DAEMON, audit, clocked, file, fix, session};
use crate::Store;
use crate::queues::{NewQueue, ReportWriter, Verdict, Visibility};
use clax_core::CoreError;
use clax_core::attribution::Attribution;
use clax_core::queue::{Consumer, ConsumerMode, LEASE_SECS, ReportersSee, State};
use clax_core::report::{ProposerKind, ResolveReason};

fn queue(st: &Store) -> String {
    st.create_queue(
        DAEMON,
        None,
        NewQueue {
            name: "App reports".into(),
            origins: vec![super::ORIGIN.into()],
            reporters_see: ReportersSee::Own,
        },
    )
    .unwrap()
    .id
}

fn consumer(st: &Store, qid: &str, name: &str, mode: ConsumerMode) -> Consumer {
    st.create_consumer(DAEMON, qid, &Attribution::Owner, name, mode)
        .unwrap()
        .0
}

/// The ID of the report `k` is offered next, if any.
fn next(st: &Store, k: &Consumer) -> Option<String> {
    st.next_for_consumer(&k.queue_id, &k.id)
        .unwrap()
        .map(|r| r.id)
}

fn send(st: &Store, qid: &str, tid: &str, to: Option<&str>) {
    st.send_report(DAEMON, qid, tid, to, "Ana", Some("u_ana"))
        .unwrap();
}

#[test]
fn a_consumers_token_names_its_queue_and_is_kept_hashed() {
    let (_d, st, _c) = clocked();
    let qid = queue(&st);
    let (k, token) = st
        .create_consumer(DAEMON, &qid, &Attribution::Owner, "ci", ConsumerMode::Auto)
        .unwrap();
    assert!(token.expose().starts_with(&format!("cxk_{qid}.{}.", k.id)));
    assert_eq!(
        st.consumer_by_token(&token.sha256_hex()).unwrap(),
        Some(k.clone())
    );
    assert_eq!(st.consumer_by_token("00").unwrap(), None);
    assert!(matches!(
        st.create_consumer(
            DAEMON,
            &qid,
            &Attribution::Owner,
            "ci",
            ConsumerMode::Manual
        ),
        Err(CoreError::Invalid {
            code: "name_taken",
            ..
        })
    ));
    assert!(matches!(
        st.create_consumer(
            DAEMON,
            &qid,
            &Attribution::Owner,
            "two words",
            ConsumerMode::Manual
        ),
        Err(CoreError::Invalid {
            code: "invalid_name",
            ..
        })
    ));
    st.delete_queue(DAEMON, &qid).unwrap();
    assert_eq!(st.consumer_by_token(&token.sha256_hex()).unwrap(), None);
    let ops: Vec<_> = audit(&st, "queue.update")
        .iter()
        .map(|b| b["op"].clone())
        .collect();
    assert_eq!(ops, ["consumer", "delete"]);
}

#[test]
fn an_auto_consumer_is_offered_unsent_reports_and_a_manual_one_only_its_own() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let auto = consumer(&st, &qid, "auto", ConsumerMode::Auto);
    let manual = consumer(&st, &qid, "manual", ConsumerMode::Manual);
    let first = file(&st, &qid, Some("emp-1"), Some("a"));
    clock.advance(1);
    let second = file(&st, &qid, Some("emp-1"), Some("b"));
    assert_eq!(
        next(&st, &auto).as_deref(),
        Some(first.as_str()),
        "oldest first"
    );
    assert_eq!(next(&st, &manual), None);

    clock.advance(1);
    send(&st, &qid, &first, Some(&manual.id));
    assert_eq!(next(&st, &manual).as_deref(), Some(first.as_str()));
    assert_eq!(
        next(&st, &auto).as_deref(),
        Some(second.as_str()),
        "a report sent to another consumer is not offered"
    );
    let r = st.report(&qid, &first, Visibility::All).unwrap().unwrap();
    assert_eq!(r.consumer.unwrap().name, "manual");

    st.set_consumer_mode(DAEMON, &qid, &auto.id, ConsumerMode::Manual)
        .unwrap();
    let auto = st.consumer(&qid, &auto.id).unwrap().unwrap();
    assert_eq!(next(&st, &auto), None);
}

#[test]
fn a_released_report_waits_for_news_and_a_lapsed_lease_leaves_it_offered() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Auto);
    let other = consumer(&st, &qid, "other", ConsumerMode::Auto);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));

    clock.advance(1);
    let lease = st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    assert_eq!(lease.report.state, State::Claimed);
    assert_eq!(lease.report.claim.as_ref().unwrap().holder_name, "fixer");
    assert_eq!(next(&st, &k), None, "a claimed report is offered to no one");
    clock.advance(LEASE_SECS + 1);
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "a lapsed lease leaves it offered"
    );

    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    clock.advance(1);
    let w = ReportWriter::Consumer(&k, None);
    st.report_reply(DAEMON, &qid, &tid, &w, "Which order?")
        .unwrap();
    st.release_as_consumer(DAEMON, &k, &tid, None, false, None)
        .unwrap();
    assert_eq!(next(&st, &k), None, "released: not offered until news");
    assert_eq!(
        next(&st, &other).as_deref(),
        Some(tid.as_str()),
        "another auto consumer is still offered it"
    );
    st.consumer_report(&k, &tid)
        .expect("a consumer reads a report it held");

    clock.advance(1);
    st.reporter_comment(DAEMON, &qid, &tid, "emp-1", "Order 7")
        .unwrap();
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "the reporter's answer is news"
    );

    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    clock.advance(1);
    st.release_as_consumer(DAEMON, &k, &tid, Some("stuck".into()), false, None)
        .unwrap();
    assert_eq!(next(&st, &k), None);
    clock.advance(1);
    send(&st, &qid, &tid, Some(&k.id));
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "a send is news"
    );

    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    clock.advance(1);
    st.release_as_consumer(DAEMON, &k, &tid, None, true, None)
        .unwrap();
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "a release to retry leaves it offered"
    );
    let r = st.report(&qid, &tid, Visibility::All).unwrap().unwrap();
    let note = r.comments.iter().find(|c| c.body == "stuck").unwrap();
    assert!(note.triage_only && note.author_name == "fixer");
}

#[test]
fn a_reopen_is_news_and_a_consumers_fix_is_its_own() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Manual);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    send(&st, &qid, &tid, Some(&k.id));
    let lease = st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    let w = ReportWriter::Consumer(&k, None);
    let r = st
        .propose_fix(DAEMON, &qid, &tid, &w, fix("Rounds the total"))
        .unwrap();
    assert_eq!(r.state, State::FixProposed);
    assert_eq!(r.fixes[0].proposer_kind, ProposerKind::Consumer);
    assert_eq!(r.fixes[0].proposer_name, "fixer");
    assert_eq!(next(&st, &k), None);
    let claims = audit(&st, "queue.claim");
    assert_eq!(claims[0]["consumer"], k.id.as_str());
    assert!(claims[0].get("session").is_none());
    let releases = audit(&st, "queue.release");
    assert_eq!(releases[0]["reason"], "fix_proposed");
    assert_eq!(releases[0]["lease_id"], lease.lease_id.as_str());

    clock.advance(1);
    st.reopen_report(
        DAEMON,
        &qid,
        &tid,
        Verdict::Reporter("emp-1"),
        "Still wrong".into(),
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "the reopened report goes back to its consumer"
    );
    let r = st.claim_as_consumer(DAEMON, &k, &tid).unwrap().report;
    assert_eq!(r.consumer.unwrap().id, k.id);
    st.resolve_report(DAEMON, &qid, &tid, &w, ResolveReason::Wontfix)
        .unwrap();
    let thread = st.get_thread(&tid).unwrap().unwrap();
    assert_eq!(thread.resolved_by.as_deref(), Some("consumer:fixer"));
}

#[test]
fn a_consumer_writes_only_under_its_own_lease_and_sees_only_its_reports() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Manual);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    let w = ReportWriter::Consumer(&k, None);
    assert!(matches!(
        st.claim_as_consumer(DAEMON, &k, &tid),
        Err(CoreError::NotFound)
    ));
    assert!(matches!(
        st.consumer_report(&k, &tid),
        Err(CoreError::NotFound)
    ));

    send(&st, &qid, &tid, Some(&k.id));
    assert!(matches!(
        st.report_reply(DAEMON, &qid, &tid, &w, "hi"),
        Err(CoreError::ClaimRequired)
    ));
    let sid = session(&st, "claude", "a");
    st.claim(DAEMON, &qid, &tid, &sid).unwrap();
    assert!(
        matches!(st.consumer_report(&k, &tid), Err(CoreError::NotFound)),
        "a report a session holds is not offered"
    );
    clock.advance(1);
    let (r, woken) = st
        .send_report(DAEMON, &qid, &tid, Some(&k.id), "Ana", Some("u_ana"))
        .unwrap();
    assert!(woken.is_some(), "a send ends another holder's lease");
    assert_eq!(r.state, State::Open);
    assert!(matches!(
        st.check_lease(&qid, &tid, &sid),
        Err(CoreError::LeaseLost)
    ));

    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    assert!(matches!(
        st.claim(DAEMON, &qid, &tid, &sid),
        Err(CoreError::ThreadTaken { name }) if name == "fixer"
    ));
    let (_, woken) = st
        .send_report(DAEMON, &qid, &tid, Some(&k.id), "Ana", Some("u_ana"))
        .unwrap();
    assert!(woken.is_none(), "a send to its holder keeps the lease");
    st.renew_as_consumer(&k, &tid, None).unwrap();

    clock.advance(LEASE_SECS + 1);
    st.claim(DAEMON, &qid, &tid, &sid).unwrap();
    assert!(matches!(
        st.report_reply(DAEMON, &qid, &tid, &w, "late"),
        Err(CoreError::LeaseLost)
    ));
    let sends = audit(&st, "queue.send");
    assert_eq!(sends.len(), 3);
    assert_eq!(sends[0]["consumer_name"], "fixer");
}

#[test]
fn deleting_a_consumer_ends_its_lease_and_unsends_its_reports() {
    let (_d, st, _c) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Manual);
    let auto = consumer(&st, &qid, "auto", ConsumerMode::Auto);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    send(&st, &qid, &tid, Some(&k.id));
    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    let changed = st.delete_consumer(DAEMON, &qid, &k.id).unwrap();
    assert_eq!(changed, std::slice::from_ref(&tid));
    let r = st.report(&qid, &tid, Visibility::All).unwrap().unwrap();
    assert_eq!((r.state, r.consumer), (State::Open, None));
    assert_eq!(next(&st, &auto).as_deref(), Some(tid.as_str()));
    assert_eq!(audit(&st, "queue.release")[0]["reason"], "consumer_removed");
    assert!(matches!(
        st.delete_consumer(DAEMON, &qid, &k.id),
        Err(CoreError::NotFound)
    ));
}

#[test]
fn next_reads_the_consumer_afresh_and_refuses_one_deleted() {
    let (_d, st, _c) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Manual);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    st.set_consumer_mode(DAEMON, &qid, &k.id, ConsumerMode::Auto)
        .unwrap();
    assert_eq!(
        next(&st, &k).as_deref(),
        Some(tid.as_str()),
        "its mode as it is now"
    );
    st.delete_consumer(DAEMON, &qid, &k.id).unwrap();
    assert!(matches!(
        st.next_for_consumer(&qid, &k.id),
        Err(CoreError::NotFound)
    ));
}

#[test]
fn a_consumer_claims_only_what_it_is_offered_now_and_never_twice() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Auto);
    let other = consumer(&st, &qid, "other", ConsumerMode::Manual);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    assert!(
        matches!(
            st.claim_as_consumer(DAEMON, &k, &tid),
            Err(CoreError::ThreadTaken { name }) if name == "fixer"
        ),
        "a second process of the consumer is refused"
    );
    clock.advance(1);
    st.release_as_consumer(DAEMON, &k, &tid, None, true, None)
        .unwrap();
    clock.advance(1);
    send(&st, &qid, &tid, Some(&other.id));
    st.consumer_report(&k, &tid)
        .expect("it still reads a report it held");
    assert!(
        matches!(
            st.claim_as_consumer(DAEMON, &k, &tid),
            Err(CoreError::NotFound)
        ),
        "a report sent to another consumer is not its to take back"
    );
}

#[test]
fn a_consumers_resolve_ends_its_lease() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Auto);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    let w = ReportWriter::Consumer(&k, None);
    st.resolve_report(DAEMON, &qid, &tid, &w, ResolveReason::Wontfix)
        .unwrap();
    clock.advance(1);
    let (r, _) = st
        .reopen_report(
            DAEMON,
            &qid,
            &tid,
            Verdict::Reporter("emp-1"),
            "Still wrong".into(),
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(r.state, State::Open);
    assert_eq!(next(&st, &k).as_deref(), Some(tid.as_str()));
    assert_eq!(audit(&st, "queue.release")[0]["reason"], "resolved");
}

#[test]
fn a_write_with_another_leases_fence_is_lease_lost() {
    let (_d, st, clock) = clocked();
    let qid = queue(&st);
    let k = consumer(&st, &qid, "fixer", ConsumerMode::Auto);
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    let first = st.claim_as_consumer(DAEMON, &k, &tid).unwrap().fence;
    clock.advance(LEASE_SECS + 1);
    let second = st.claim_as_consumer(DAEMON, &k, &tid).unwrap().fence;
    assert_eq!(second, first + 1);
    let stale = ReportWriter::Consumer(&k, Some(first));
    assert!(matches!(
        st.report_reply(DAEMON, &qid, &tid, &stale, "late"),
        Err(CoreError::LeaseLost)
    ));
    assert!(matches!(
        st.propose_fix(DAEMON, &qid, &tid, &stale, fix("late")),
        Err(CoreError::LeaseLost)
    ));
    assert!(matches!(
        st.resolve_report(DAEMON, &qid, &tid, &stale, ResolveReason::Other),
        Err(CoreError::LeaseLost)
    ));
    assert!(matches!(
        st.renew_as_consumer(&k, &tid, Some(first)),
        Err(CoreError::LeaseLost)
    ));
    assert!(matches!(
        st.release_as_consumer(DAEMON, &k, &tid, None, false, Some(first)),
        Err(CoreError::LeaseLost)
    ));
    let live = ReportWriter::Consumer(&k, Some(second));
    st.report_reply(DAEMON, &qid, &tid, &live, "on it").unwrap();
    st.renew_as_consumer(&k, &tid, Some(second)).unwrap();
}

#[test]
fn a_consumer_is_deleted_whatever_its_leases_artifact() {
    let (_d, st, _c) = clocked();
    let qid = queue(&st);
    let (k, token) = st
        .create_consumer(
            DAEMON,
            &qid,
            &Attribution::Owner,
            "fixer",
            ConsumerMode::Auto,
        )
        .unwrap();
    let tid = file(&st, &qid, Some("emp-1"), Some("a"));
    let aid = st
        .report(&qid, &tid, Visibility::All)
        .unwrap()
        .unwrap()
        .artifact
        .id;
    st.claim_as_consumer(DAEMON, &k, &tid).unwrap();
    st.delete_artifact(DAEMON, &clax_core::ArtifactId::parse(&aid).unwrap())
        .unwrap();
    st.delete_consumer(DAEMON, &qid, &k.id).unwrap();
    assert_eq!(st.consumer_by_token(&token.sha256_hex()).unwrap(), None);
}
