use super::*;
use crate::github::GitHubUser;
use crate::hosted::SignedIn;
use crate::shares::{ShareAccess, ShareTo};
use crate::test_util::{DAEMON, artifact, store_with_clock};
use clax_core::access::verify_ticket;
use clax_core::rights::Rights;
use clax_core::working::{Clock, ManualClock};
use std::sync::Arc;

const T0: &str = "2026-12-17T12:00:00Z";

/// A hosted store with the owner (Ada) and person Mia, signed in.
fn hosted() -> (tempfile::TempDir, Arc<ManualClock>, Store, SignedIn) {
    let (d, clock, st, _, mia) = hosted_with_owner();
    (d, clock, st, mia)
}

/// [`hosted`], and the owner's session.
fn hosted_with_owner() -> (
    tempfile::TempDir,
    Arc<ManualClock>,
    Store,
    SignedIn,
    SignedIn,
) {
    let clock = Arc::new(ManualClock::at(T0));
    let (d, st) = store_with_clock(clock.clone());
    let ada = st.hosted_setup(DAEMON, "Ada").unwrap();
    let mia = sign_in(&st);
    (d, clock, st, ada, mia)
}

/// Mia signed in again: a session of her own.
fn sign_in(st: &Store) -> SignedIn {
    let user = GitHubUser {
        id: 7,
        login: "mia-k".into(),
        name: None,
        avatar_url: None,
    };
    st.github_sign_in(DAEMON, &user, false).unwrap().0
}

fn pid(s: &SignedIn) -> String {
    s.who.viewer.public_id.clone()
}

fn session(s: &SignedIn) -> String {
    browser_session_id(&s.session.sha256_hex())
}

/// A clax of the owner's whose record moved to its shell object.
fn moved(st: &Store) -> ArtifactId {
    let aid = artifact(st, None);
    st.access_moving(&aid).unwrap();
    st.access_moved(&aid, 0).unwrap();
    aid
}

fn share(st: &Store, aid: &ArtifactId, to: &SignedIn) {
    st.share_artifact_for_test(
        DAEMON,
        aid.as_str(),
        &ShareTo::Person(pid(to)),
        ShareAccess::Viewer,
        None,
    )
    .unwrap();
}

/// What is owed, as `(clax, kind, subject)`, in order.
fn owed(st: &Store) -> Vec<(String, &'static str, String)> {
    let mut out: Vec<_> = (st.access_notices_due(100).unwrap().into_iter())
        .map(|d| (d.owed.artifact, d.owed.kind.as_str(), d.owed.subject))
        .collect();
    out.sort();
    out
}

fn notice(st: &Store, aid: &ArtifactId, kind: NoticeKind) -> Due {
    (st.access_notices_due(100).unwrap().into_iter())
        .find(|d| d.owed.artifact == aid.as_str() && d.owed.kind == kind)
        .unwrap()
}

fn narrow() -> Rights {
    Rights::preset(clax_core::rights::PRESET_READER).unwrap()
}

/// Reopens the store on its home: what a crash between a change's commit
/// and its send leaves.
fn reopened(st: Store, clock: &Arc<ManualClock>) -> Store {
    let home = st.home().clone();
    drop(st);
    Store::open_with_clock(&home, clock.clone()).unwrap()
}

#[test]
fn a_change_of_a_person_owes_a_notice_to_each_clax_recorded_or_shared_and_survives_a_crash() {
    let (_d, clock, st, mia) = hosted();
    let shared = moved(&st);
    share(&st, &shared, &mia);
    let recorded = moved(&st);
    let r = st
        .access_record_pass(&recorded, &session(&mia), &pid(&mia))
        .unwrap();
    assert!(r.recorded);
    let _neither = moved(&st);
    // Shared, but its record never moved: its import reads the rows.
    let unmoved = artifact(&st, None);
    share(&st, &unmoved, &mia);
    assert_eq!(owed(&st), vec![], "a share owes nothing");
    let before = st.access_person(&pid(&mia)).unwrap().unwrap();

    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    let st = reopened(st, &clock);
    let mut want = vec![
        (shared.as_str().to_string(), "person", pid(&mia)),
        (recorded.as_str().to_string(), "person", pid(&mia)),
    ];
    want.sort();
    assert_eq!(owed(&st), want, "owed in the change's own transaction");
    let d = notice(&st, &recorded, NoticeKind::Person);
    assert_eq!(d.owed.revision, before.revision + 1);
    assert_eq!(
        d.notice,
        Some(Notice::Person {
            person: pid(&mia),
            rights: PersonRights {
                revision: before.revision + 1,
                rights: Some(narrow()),
                named: true,
            },
        })
    );
    // The same rights again change nothing, and owe nothing more.
    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    assert_eq!(
        st.access_person(&pid(&mia)).unwrap().unwrap().revision,
        before.revision + 1
    );
}

#[test]
fn a_removal_owes_each_clax_the_person_made_a_maker_notice_and_a_reinstatement_replaces_it() {
    let (_d, _c, st, mia) = hosted();
    let made = moved(&st);
    st.with_tx(|tx| {
        tx.execute(
            "UPDATE artifacts SET person = ?2 WHERE id = ?1",
            params![made.as_str(), pid(&mia)],
        )?;
        Ok(())
    })
    .unwrap();
    let shared = moved(&st);
    share(&st, &shared, &mia);

    st.revoke_person(DAEMON, &pid(&mia)).unwrap();
    let removed = st.access_person(&pid(&mia)).unwrap().unwrap();
    assert_eq!(removed.rights, None);
    assert_eq!(
        notice(&st, &made, NoticeKind::Maker).notice,
        Some(Notice::Maker {
            revision: removed.revision,
            down: true
        })
    );
    assert_eq!(
        notice(&st, &shared, NoticeKind::Person).notice,
        Some(Notice::Person {
            person: pid(&mia),
            rights: removed.clone()
        })
    );

    // Reinstated before anything was sent: one notice each, the newer.
    st.reinstate_person(DAEMON, &pid(&mia)).unwrap();
    let back = st.access_person(&pid(&mia)).unwrap().unwrap();
    assert!(back.revision > removed.revision);
    assert!(back.rights.is_some());
    let maker = notice(&st, &made, NoticeKind::Maker);
    assert_eq!(maker.owed.revision, back.revision);
    assert_eq!(
        maker.notice,
        Some(Notice::Maker {
            revision: back.revision,
            down: false
        })
    );
    assert_eq!(
        owed(&st),
        {
            let mut want = vec![
                (made.as_str().to_string(), "maker", pid(&mia)),
                (shared.as_str().to_string(), "person", pid(&mia)),
            ];
            want.sort();
            want
        },
        "her own clax, where no session of hers was recorded, is owed the maker notice alone"
    );
}

#[test]
fn a_sign_out_owes_a_notice_to_its_own_sessions_claxen_alone_and_expiry_owes_none() {
    let (_d, clock, st, mia) = hosted();
    let laptop = sign_in(&st);
    let (x, y) = (moved(&st), moved(&st));
    assert!(
        st.access_record_pass(&x, &session(&mia), &pid(&mia))
            .unwrap()
            .recorded
    );
    assert!(
        st.access_record_pass(&y, &session(&laptop), &pid(&mia))
            .unwrap()
            .recorded
    );

    st.end_browser_session(DAEMON, mia.session.expose(), "sign_out")
        .unwrap();
    assert_eq!(
        owed(&st),
        vec![(x.as_str().to_string(), "session", session(&mia))]
    );
    assert_eq!(
        notice(&st, &x, NoticeKind::Session).notice,
        Some(Notice::Session {
            session: session(&mia),
            at: clock.now().timestamp()
        })
    );
    // Its record went with it: a later change of Mia reaches the session
    // that is still live, not the one that ended.
    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    assert!(owed(&st).contains(&(y.as_str().to_string(), "person", pid(&mia))));
    assert!(!owed(&st).contains(&(x.as_str().to_string(), "person", pid(&mia))));

    // A session that expires owes nothing; one deleted while live does.
    let n = owed(&st).len();
    clock.advance(crate::hosted::SESSION_TTL_SECS + 1);
    assert_eq!(owed(&st).len(), n);
    let z = moved(&st);
    let phone = sign_in(&st);
    assert!(
        st.access_record_pass(&z, &session(&phone), &pid(&mia))
            .unwrap()
            .recorded
    );
    st.with_tx(|tx| {
        tx.execute(
            "DELETE FROM browser_sessions WHERE sha256 = ?1",
            params![phone.session.sha256_hex()],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(owed(&st).contains(&(z.as_str().to_string(), "session", session(&phone))));
}

#[test]
fn a_first_pass_is_recorded_only_for_a_live_session_of_its_person() {
    let (_d, clock, st, mia) = hosted();
    let x = moved(&st);
    let ada = st.owner_viewer(true).unwrap().public_id;
    // Another person's session, and no session at all.
    let r = st.access_record_pass(&x, &session(&mia), &ada).unwrap();
    assert!(!r.recorded);
    assert!(
        !st.access_record_pass(&x, "browser-00000000000000000000", &pid(&mia))
            .unwrap()
            .recorded
    );
    assert!(matches!(
        st.access_record_pass(&x, &session(&mia), "nobody"),
        Err(CoreError::NotFound)
    ));

    // Ended: refused, with what the instance says of her.
    let laptop = sign_in(&st);
    st.end_browser_session(DAEMON, laptop.session.expose(), "sign_out")
        .unwrap();
    let r = st
        .access_record_pass(&x, &session(&laptop), &pid(&mia))
        .unwrap();
    assert!(!r.recorded);
    assert_eq!(r.rights, st.access_person(&pid(&mia)).unwrap().unwrap());
    assert_eq!(r.session, session(&laptop));

    // A removed person's: refused, and says so.
    st.revoke_person(DAEMON, &pid(&mia)).unwrap();
    let r = st
        .access_record_pass(&x, &session(&mia), &pid(&mia))
        .unwrap();
    assert!(!r.recorded);
    assert_eq!(r.rights.rights, None);
    st.reinstate_person(DAEMON, &pid(&mia)).unwrap();
    assert!(
        st.access_record_pass(&x, &session(&mia), &pid(&mia))
            .unwrap()
            .recorded
    );

    // Expired: refused.
    clock.advance(crate::hosted::SESSION_TTL_SECS + 1);
    let phone_was_live = st
        .access_record_pass(&x, &session(&mia), &pid(&mia))
        .unwrap();
    assert!(!phone_was_live.recorded);
}

#[test]
fn a_ticket_carries_the_live_sessions_person_revision_rights_and_name() {
    let (_d, clock, st, ada, mia) = hosted_with_owner();
    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    let (signed, claims) = st
        .access_ticket(&mia.session.sha256_hex())
        .unwrap()
        .unwrap();
    let now = clock.now().timestamp();
    let key = st.access_ticket_key().unwrap().verifying_key();
    let verified = verify_ticket(signed.expose(), &[key], now).unwrap();
    assert_eq!(verified.claims(), &claims);
    assert_eq!(claims.session, session(&mia));
    assert_eq!(claims.person, pid(&mia));
    assert_eq!(
        claims.person_rights,
        st.access_person(&pid(&mia)).unwrap().unwrap()
    );
    assert_eq!(claims.person_rights.rights, Some(narrow()));
    assert!(claims.person_rights.named);
    assert_eq!(claims.issued, now);
    assert_eq!(
        claims.session_expires,
        unix(&mia.expires_at).unwrap(),
        "the session's own expiry"
    );
    assert_eq!(ticket_expires(&claims), now + TICKET_LIFE_S);

    // The owner's carries whole rights; none for an ended or removed one.
    let (_, c) = st
        .access_ticket(&ada.session.sha256_hex())
        .unwrap()
        .unwrap();
    assert_eq!(c.person_rights.rights, Some(Rights::full()));
    st.revoke_person(DAEMON, &pid(&mia)).unwrap();
    assert!(
        st.access_ticket(&mia.session.sha256_hex())
            .unwrap()
            .is_none()
    );
    st.reinstate_person(DAEMON, &pid(&mia)).unwrap();
    st.end_browser_session(DAEMON, mia.session.expose(), "sign_out")
        .unwrap();
    assert!(
        st.access_ticket(&mia.session.sha256_hex())
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_notice_taken_at_an_older_revision_than_owed_since_stays_owed() {
    let (_d, _c, st, mia) = hosted();
    let x = moved(&st);
    share(&st, &x, &mia);
    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    let first = notice(&st, &x, NoticeKind::Person);
    let sent = first.notice.as_ref().unwrap().revision();
    // Changed again while the first was on its way.
    st.set_person_rights(DAEMON, &pid(&mia), None).unwrap();
    st.access_notice_taken(&first.owed, sent).unwrap();
    let again = notice(&st, &x, NoticeKind::Person);
    assert_eq!(again.owed.revision, sent + 1);
    st.access_notice_taken(&again.owed, sent + 1).unwrap();
    assert_eq!(owed(&st), vec![]);
}

#[test]
fn a_failed_send_is_due_again_after_a_backoff_that_grows() {
    let (_d, clock, st, mia) = hosted();
    let x = moved(&st);
    share(&st, &x, &mia);
    st.set_person_rights(DAEMON, &pid(&mia), Some(narrow()))
        .unwrap();
    assert_eq!(st.access_notice_next_try().unwrap(), Some(clock.now()));
    let d = notice(&st, &x, NoticeKind::Person);
    st.access_notice_failed(&d.owed).unwrap();
    assert_eq!(owed(&st), vec![], "not due before its wait");
    let base = NOTICE_RETRY_BASE.as_secs() as i64;
    assert_eq!(
        st.access_notice_next_try().unwrap(),
        Some(clock.now() + chrono::Duration::seconds(base))
    );
    clock.advance(base);
    assert_eq!(owed(&st).len(), 1);
    st.access_notice_failed(&d.owed).unwrap();
    clock.advance(base);
    assert_eq!(owed(&st), vec![], "the second wait is twice the first");
    clock.advance(base);
    assert_eq!(owed(&st).len(), 1);
}
