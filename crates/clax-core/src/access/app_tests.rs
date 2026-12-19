//! The app object's rules, and the schedules of the access model
//! (`antithesis/access-model`, tests/holes.rs and tests/teeth.rs) that
//! concern it, each replayed as the messages the app object takes.

use super::*;
use crate::access::messages::GenerationAnswer;
use crate::access::{SessionHolder, SigningKey};

const NOW: i64 = 1_800_000_000;
const CLAX: &str = "clax_1";
const DAY: i64 = 86_400;
const NONCE: u64 = 0x5eed;

type Sock = u32;

fn shell() -> SigningKey {
    SigningKey::from_seed(&[2; 32])
}

fn generation(g: u64, open: bool) -> Generation {
    Generation {
        generation: g,
        open,
        shell_key: shell().verifying_key().into(),
    }
}

fn sign(claims: &PassClaims) -> String {
    shell().sign_pass(claims).unwrap().expose().to_owned()
}

fn claims(session: &str, level: Level, generation: u64, proved: i64) -> PassClaims {
    PassClaims {
        clax: CLAX.into(),
        level,
        generation,
        proved,
        holder: Holder::Session(SessionHolder {
            person: format!("per_{session}"),
            session: session.into(),
            session_expires: NOW + 30 * DAY,
        }),
    }
}

/// A view pass of `session` at `generation`, proved at `NOW`.
fn pass(session: &str, generation: u64) -> String {
    sign(&claims(session, Level::View, generation, NOW))
}

fn facts_at(g: u64, open: bool) -> StoredFacts {
    StoredFacts {
        current: Some(generation(g, open)),
        ended: BTreeMap::new(),
    }
}

fn app_at(g: u64) -> AppObject {
    AppObject::wake(CLAX, facts_at(g, false), NONCE)
}

fn read(pass: &str) -> Request<'_> {
    Request {
        pass: Some(pass),
        needs: Level::View,
        page_load: false,
    }
}

fn load(pass: &str) -> Request<'_> {
    Request {
        page_load: true,
        ..read(pass)
    }
}

/// A decision, with a pass's claims left out: `Pass` is served on a pass's
/// authority, `Visitor` on an anonymous visitor's.
#[derive(Debug, PartialEq)]
enum D {
    Pass,
    Visitor,
    Renewed(String),
    Refuse(Refusal),
    Redirect,
    Wait(RenewalKey),
}

fn d(x: Decision) -> D {
    match x {
        Decision::Serve(Authority::Pass(_)) => D::Pass,
        Decision::Serve(Authority::Visitor) => D::Visitor,
        Decision::ServeRenewed { pass, .. } => D::Renewed(pass),
        Decision::Refuse(r) => D::Refuse(r),
        Decision::Redirect => D::Redirect,
        Decision::Wait(k) => D::Wait(k),
    }
}

fn both((x, send): (Decision, Vec<ToShell>)) -> (D, Vec<ToShell>) {
    (d(x), send)
}

fn decision(app: &mut AppObject, req: &Request<'_>, now: i64) -> D {
    d(app.decide(req, now).0)
}

fn renew(pass: &str, generation: u64) -> ToShell {
    ToShell::Renew {
        pass: pass.into(),
        generation,
    }
}

fn ended(session: &str, learned_at: i64) -> ToApp {
    ToApp::SessionEnded(EndedSession {
        session: session.into(),
        learned_at,
    })
}

fn socket(pass: &str) -> SocketAttachment {
    SocketAttachment {
        pass: Some(pass.into()),
        needs: Level::View,
    }
}

const NO_SOCKETS: &[(Sock, SocketAttachment)] = &[];

/// Every step's writes, applied to the facts it woke with, are what it
/// keeps: storage rebuilt from them wakes the same object.
fn replay(start: StoredFacts, steps: &[&Step<Sock>]) -> StoredFacts {
    let mut facts = start;
    for step in steps {
        for w in &step.writes {
            facts.apply(w);
        }
    }
    facts
}

// Rule 2.

#[test]
fn rule_2_serves_a_current_pass_until_the_hard_limit() {
    let mut app = app_at(3);
    assert_eq!(decision(&mut app, &read(&pass("ses_a", 3)), NOW), D::Pass);
    assert_eq!(decision(&mut app, &read(&pass("ses_a", 4)), NOW), D::Pass);
    let p = pass("ses_a", 3);
    assert_eq!(decision(&mut app, &read(&p), NOW + HARD_LIMIT_S), D::Pass);
    assert_eq!(
        decision(&mut app, &read(&p), NOW + HARD_LIMIT_S + 1),
        D::Refuse(Refusal::NotServed(NotServed::ProvedTooLongAgo))
    );
}

#[test]
fn rule_2_refuses_another_clax_s_pass_and_another_key_s() {
    let mut app = app_at(1);
    let mut other = claims("ses_a", Level::View, 1, NOW);
    other.clax = "clax_2".into();
    assert_eq!(
        decision(&mut app, &read(&sign(&other)), NOW),
        D::Refuse(Refusal::Invalid(Refused::OtherClax))
    );
    let forged = SigningKey::from_seed(&[9; 32])
        .sign_pass(&claims("ses_a", Level::View, 1, NOW))
        .unwrap();
    assert_eq!(
        decision(&mut app, &read(forged.expose()), NOW),
        D::Refuse(Refusal::Invalid(Refused::UnknownKey))
    );
}

/// teeth: `check_10_catches_an_app_object_that_ignores_expiry`.
#[test]
fn rule_2_refuses_a_pass_at_its_session_s_expiry() {
    let mut app = app_at(1);
    let p = pass("ses_a", 1);
    let expires = NOW + 30 * DAY;
    // Proved within the hard limit of the expiry, served the second before.
    let late = sign(&claims("ses_a", Level::View, 1, expires - 10));
    assert_eq!(decision(&mut app, &read(&late), expires - 1), D::Pass);
    assert_eq!(
        decision(&mut app, &read(&late), expires),
        D::Refuse(Refusal::NotServed(NotServed::SessionExpired))
    );
    assert!(matches!(
        decision(&mut app, &read(&p), expires),
        D::Refuse(_)
    ));
}

#[test]
fn rule_2_serves_no_pass_only_while_open_and_only_an_anonymous_visitor_s_needs() {
    let anon = |needs, page_load| Request {
        pass: None,
        needs,
        page_load,
    };
    let mut closed = app_at(1);
    assert_eq!(
        decision(&mut closed, &anon(Level::Public, false), NOW),
        D::Refuse(Refusal::NotOpen)
    );
    assert_eq!(
        decision(&mut closed, &anon(Level::Public, true), NOW),
        D::Redirect
    );

    let mut open = AppObject::wake(CLAX, facts_at(1, true), NONCE);
    assert_eq!(
        decision(&mut open, &anon(Level::Public, false), NOW),
        D::Visitor
    );
    assert_eq!(
        decision(&mut open, &anon(Level::Interact, false), NOW),
        D::Refuse(Refusal::NotOpen)
    );
    // A pass refused for its own sake leaves the visitor's access.
    let ended_pass = pass("ses_a", 1);
    let _ = open.take(ended("ses_a", NOW), NO_SOCKETS, NOW);
    let req = Request {
        needs: Level::Public,
        ..read(&ended_pass)
    };
    assert_eq!(decision(&mut open, &req, NOW), D::Visitor);
}

// Rule 3.

/// teeth: `invariant_1_catches_an_app_object_that_takes_a_smaller_generation`
/// and `invariant_5_catches_opening_the_site_without_raising_the_generation`:
/// the open fact travels with the generation that set it.
#[test]
fn rule_3_takes_only_a_larger_generation_and_acknowledges_the_largest_held() {
    let mut app = app_at(5);
    let old = app.take(ToApp::Generation(generation(4, true)), NO_SOCKETS, NOW);
    assert_eq!(old.writes, vec![]);
    assert_eq!(old.send, vec![ToShell::GenerationKept { generation: 5 }]);
    let same = app.take(ToApp::Generation(generation(5, true)), NO_SOCKETS, NOW);
    assert_eq!(same.writes, vec![]);
    assert!(!app.facts().current.as_ref().unwrap().open);

    let new = app.take(ToApp::Generation(generation(6, true)), NO_SOCKETS, NOW);
    assert_eq!(new.writes, vec![Write::Current(generation(6, true))]);
    assert_eq!(new.send, vec![ToShell::GenerationKept { generation: 6 }]);
    assert_eq!(replay(facts_at(5, false), &[&new]), *app.facts());
    assert_eq!(
        decision(
            &mut app,
            &Request {
                pass: None,
                needs: Level::Public,
                page_load: false
            },
            NOW
        ),
        D::Visitor
    );
}

/// holes: `an_erased_app_object_serves_a_pass_a_confirmed_change_revoked`
/// (Unshare, the generation delivered, the app object's storage erased).
#[test]
fn rule_3_an_erased_app_object_serves_nothing_and_takes_only_its_own_answer() {
    let mut app = AppObject::wake(CLAX, StoredFacts::default(), NONCE);
    let revoked = pass("ses_bo", 1);
    assert_eq!(
        both(app.decide(&read(&revoked), NOW)),
        (
            D::Refuse(Refusal::NoGeneration),
            vec![ToShell::AskGeneration { nonce: NONCE }]
        )
    );
    // One question at a time; asked again once no answer has come.
    assert_eq!(app.decide(&read(&revoked), NOW + 1).1, vec![]);
    assert_eq!(
        app.decide(&load(&revoked), NOW + ASK_AGAIN_S).1,
        vec![ToShell::AskGeneration { nonce: NONCE }]
    );
    // A generation sent to it is ignored, acknowledged with nothing.
    let sent = app.take(ToApp::Generation(generation(2, false)), NO_SOCKETS, NOW);
    assert_eq!(sent.writes, vec![]);
    assert!(
        sent.send
            .iter()
            .all(|m| !matches!(m, ToShell::GenerationKept { .. }))
    );
    // An answer to another question (an earlier life's) is ignored.
    let answer = |nonce| {
        ToApp::GenerationAnswer(GenerationAnswer {
            nonce,
            current: generation(2, false),
            ended: vec![],
        })
    };
    assert_eq!(app.take(answer(NONCE + 1), NO_SOCKETS, NOW).writes, vec![]);
    let own = app.take(answer(NONCE), NO_SOCKETS, NOW);
    assert_eq!(own.writes, vec![Write::Current(generation(2, false))]);
    assert_eq!(own.send, vec![ToShell::GenerationKept { generation: 2 }]);
    assert_eq!(replay(StoredFacts::default(), &[&own]), *app.facts());
    // The revoked pass is not served: it is renewed in place, by its record.
    assert!(matches!(
        decision(&mut app, &read(&revoked), NOW),
        D::Wait(_)
    ));
}

#[test]
fn rule_3_an_object_with_no_generation_asks_from_its_alarm() {
    let mut app = AppObject::wake(CLAX, StoredFacts::default(), NONCE);
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW), Some(NOW));
    let step = app.alarm(NO_SOCKETS, NOW);
    assert_eq!(step.send, vec![ToShell::AskGeneration { nonce: NONCE }]);
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW), Some(NOW + ASK_AGAIN_S));
}

// Rule 7.

/// holes: `an_erased_app_object_that_ignores_an_ended_session_serves_it`
/// (SignOut, WipeApp, then the answer and the notice, either order).
#[test]
fn rule_7_an_erased_app_object_keeps_an_ended_session_its_answer_omits() {
    for notice_first in [true, false] {
        let mut app = AppObject::wake(CLAX, StoredFacts::default(), NONCE);
        let p = pass("ses_a", 1);
        let _ = app.decide(&read(&p), NOW);
        let answer = ToApp::GenerationAnswer(GenerationAnswer {
            nonce: NONCE,
            current: generation(1, false),
            ended: vec![],
        });
        let mut steps = Vec::new();
        for msg in if notice_first {
            [ended("ses_a", NOW), answer]
        } else {
            [answer, ended("ses_a", NOW)]
        } {
            steps.push(app.take(msg, NO_SOCKETS, NOW));
        }
        assert!(
            steps
                .iter()
                .any(|s| s.send.contains(&ToShell::SessionEndedKept {
                    session: "ses_a".into()
                }))
        );
        assert_eq!(
            decision(&mut app, &read(&p), NOW),
            D::Refuse(Refusal::NotServed(NotServed::SessionEnded))
        );
        let refs: Vec<&Step<Sock>> = steps.iter().collect();
        assert_eq!(replay(StoredFacts::default(), &refs), *app.facts());
    }
}

/// teeth: `check_7_catches_an_answer_to_an_erased_app_object_without_the_ended_sessions`.
#[test]
fn rule_7_takes_the_ended_sessions_its_answer_carries() {
    let mut app = AppObject::wake(CLAX, StoredFacts::default(), NONCE);
    let step = app.take(
        ToApp::GenerationAnswer(GenerationAnswer {
            nonce: NONCE,
            current: generation(1, false),
            ended: vec![
                EndedSession {
                    session: "ses_a".into(),
                    learned_at: NOW - 10,
                },
                EndedSession {
                    session: "ses_old".into(),
                    learned_at: NOW - HARD_LIMIT_S - 1,
                },
            ],
        }),
        NO_SOCKETS,
        NOW,
    );
    assert_eq!(
        app.facts().ended,
        BTreeMap::from([("ses_a".to_owned(), NOW - 10)])
    );
    assert_eq!(replay(StoredFacts::default(), &[&step]), *app.facts());
    assert!(matches!(
        decision(&mut app, &read(&pass("ses_a", 1)), NOW),
        D::Refuse(_)
    ));
}

/// holes: `a_duplicated_sign_out_notice_raises_the_generation_twice`, and
/// `an_ended_session_told_once_and_lost_is_served`: a notice taken again
/// (sent again from the shell object's alarm) changes nothing, and is
/// acknowledged again.
#[test]
fn rule_7_a_notice_taken_twice_changes_nothing_and_raises_no_generation() {
    let mut app = app_at(1);
    let first = app.take(ended("ses_a", NOW), NO_SOCKETS, NOW);
    assert_eq!(
        first.writes,
        vec![Write::Ended(EndedSession {
            session: "ses_a".into(),
            learned_at: NOW
        })]
    );
    let kept = vec![ToShell::SessionEndedKept {
        session: "ses_a".into(),
    }];
    assert_eq!(first.send, kept);
    // A crash after keeping it: the object wakes from storage.
    let mut app = AppObject::wake(CLAX, replay(facts_at(1, false), &[&first]), NONCE + 1);
    let again = app.take(ended("ses_a", NOW + 5), NO_SOCKETS, NOW + 10);
    assert_eq!(again.writes, vec![]);
    assert_eq!(again.send, kept);
    assert_eq!(app.facts().ended["ses_a"], NOW);
    assert_eq!(app.facts().current, Some(generation(1, false)));
}

/// holes: `a_sign_out_that_raises_the_generation_cuts_off_the_other_session`;
/// teeth: `check_6_catches_a_sign_out_that_ends_the_person_s_other_session`.
#[test]
fn rule_7_a_sign_out_touches_only_its_own_session() {
    let mut app = app_at(1);
    let mine = pass("ses_a", 1);
    // The same person's other session.
    let mut other_claims = claims("ses_b", Level::View, 1, NOW);
    other_claims.holder = Holder::Session(SessionHolder {
        person: "per_ses_a".into(),
        session: "ses_b".into(),
        session_expires: NOW + 30 * DAY,
    });
    let other = sign(&other_claims);
    let sockets = [(1, socket(&mine)), (2, socket(&other))];
    let step = app.take(ended("ses_a", NOW), &sockets, NOW);
    assert_eq!(
        step.sockets,
        vec![SocketAction::Close {
            socket: 1,
            why: Refusal::NotServed(NotServed::SessionEnded)
        }]
    );
    assert_eq!(app.facts().current, Some(generation(1, false)));
    assert_eq!(decision(&mut app, &read(&other), NOW), D::Pass);
    // A page load of the ended session goes for a fresh sign-in.
    assert_eq!(decision(&mut app, &load(&mine), NOW), D::Redirect);
}

/// teeth: `invariant_5_catches_an_app_object_that_forgets_an_ended_session_at_the_hard_limit`.
#[test]
fn rule_7_keeps_an_ended_session_until_the_hard_limit_has_passed() {
    let mut app = app_at(1);
    let at_limit = app.take(ended("ses_a", NOW - HARD_LIMIT_S), NO_SOCKETS, NOW);
    assert_eq!(at_limit.writes.len(), 1);
    let past = app.take(ended("ses_b", NOW - HARD_LIMIT_S - 1), NO_SOCKETS, NOW);
    assert_eq!(past.writes, vec![]);
    assert_eq!(
        past.send,
        vec![ToShell::SessionEndedKept {
            session: "ses_b".into()
        }]
    );
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW), Some(NOW + 1));
    assert_eq!(app.alarm(NO_SOCKETS, NOW).writes, vec![]);
    let forget = app.alarm(NO_SOCKETS, NOW + 1);
    assert_eq!(
        forget.writes,
        vec![Write::Forget {
            session: "ses_a".into()
        }]
    );
    assert!(app.facts().ended.is_empty());
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW + 1), None);
}

// Rule 11.

/// teeth: `check_12_catches_an_app_object_that_does_not_renew_in_place`.
#[test]
fn rule_11_a_pass_refused_only_for_its_generation_is_renewed_in_place() {
    let mut app = app_at(1);
    let ann = pass("ses_ann", 1);
    // Bo is unshared: the generation rises.
    let _ = app.take(ToApp::Generation(generation(2, false)), NO_SOCKETS, NOW);
    let key = RenewalKey {
        pass: ann.clone(),
        generation: 2,
    };
    assert_eq!(
        both(app.decide(&read(&ann), NOW)),
        (D::Wait(key.clone()), vec![renew(&ann, 2)])
    );
    // One ask at a time for a pass and generation.
    assert_eq!(
        both(app.decide(&load(&ann), NOW + 1)),
        (D::Wait(key.clone()), vec![])
    );

    let renewed = pass("ses_ann", 2);
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: ann.clone(),
            generation: 2,
            renewed: Some(renewed.clone()),
        }),
        NO_SOCKETS,
        NOW + 1,
    );
    let r = step.renewed.unwrap();
    assert_eq!(r.key(), key);
    assert_eq!(
        d(app.decide_renewed(&r, &read(&ann), NOW + 1).0),
        D::Renewed(renewed)
    );
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW + 1), None);
}

/// Whoever lost access is refused by the renewal.
#[test]
fn rule_11_a_refused_renewal_refuses_the_request() {
    let mut app = app_at(2);
    let bo = pass("ses_bo", 1);
    let _ = app.decide(&read(&bo), NOW);
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: bo.clone(),
            generation: 2,
            renewed: None,
        }),
        NO_SOCKETS,
        NOW,
    );
    assert_eq!(
        d(app
            .decide_renewed(&step.renewed.unwrap(), &read(&bo), NOW)
            .0),
        D::Refuse(Refusal::RenewalRefused)
    );
}

/// holes: `rule_11_asks_once_and_a_lost_ask_is_never_made_again` (Unshare
/// Bo, the generation delivered, Ann's page load, its ask dropped).
#[test]
fn rule_11_a_lost_ask_is_made_again() {
    let mut app = app_at(2);
    let ann = pass("ses_ann", 1);
    assert_eq!(app.decide(&load(&ann), NOW).1, vec![renew(&ann, 2)]);
    // Dropped. The alarm rings when an answer is overdue and asks again.
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW), Some(NOW + ASK_AGAIN_S));
    assert_eq!(app.alarm(NO_SOCKETS, NOW + 1).send, vec![]);
    assert_eq!(
        app.alarm(NO_SOCKETS, NOW + ASK_AGAIN_S).send,
        vec![renew(&ann, 2)]
    );
    // And so does a request once the answer is overdue.
    assert_eq!(
        app.decide(&read(&ann), NOW + 2 * ASK_AGAIN_S).1,
        vec![renew(&ann, 2)]
    );
    // A request's ask is given up once no request can still be waiting.
    let _ = app.alarm(NO_SOCKETS, NOW + GIVE_UP_S + 1);
    assert_eq!(app.next_alarm(NO_SOCKETS, NOW + GIVE_UP_S + 1), None);
}

/// teeth: `invariant_1_catches_a_renewed_pass_served_by_the_answer_alone`:
/// a second change lands between the ask and the answer.
#[test]
fn rule_11_an_answer_is_checked_against_the_generation_held_when_it_arrives() {
    let mut app = app_at(2);
    let ann = pass("ses_ann", 1);
    let _ = app.decide(&read(&ann), NOW);
    let _ = app.take(ToApp::Generation(generation(3, false)), NO_SOCKETS, NOW);
    let renewed = pass("ses_ann", 2);
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: ann.clone(),
            generation: 2,
            renewed: Some(renewed.clone()),
        }),
        NO_SOCKETS,
        NOW,
    );
    let r = step.renewed.unwrap();
    assert_eq!(
        both(app.decide_renewed(&r, &read(&ann), NOW)),
        (
            D::Wait(RenewalKey {
                pass: renewed.clone(),
                generation: 3
            }),
            vec![renew(&renewed, 3)]
        )
    );
}

/// teeth: `check_8_catches_a_tab_of_its_own_never_redirected`: past the
/// re-proof limit, or once the session expired, a page load is redirected;
/// a request that is not a page load is served until the hard limit while
/// its generation is current.
#[test]
fn rule_11_a_page_load_past_the_re_proof_limit_or_expiry_is_redirected() {
    let mut app = app_at(1);
    let p = pass("ses_a", 1);
    assert_eq!(decision(&mut app, &load(&p), NOW + REPROOF_S), D::Pass);
    assert_eq!(
        decision(&mut app, &load(&p), NOW + REPROOF_S + 1),
        D::Redirect
    );
    assert_eq!(decision(&mut app, &read(&p), NOW + REPROOF_S + 1), D::Pass);
    assert_eq!(decision(&mut app, &read(&p), NOW + HARD_LIMIT_S), D::Pass);
    // Stale and past the re-proof limit: a re-proof, not a renewal.
    let _ = app.take(ToApp::Generation(generation(2, false)), NO_SOCKETS, NOW);
    assert_eq!(
        both(app.decide(&load(&p), NOW + REPROOF_S + 1)),
        (D::Redirect, vec![])
    );
    let late = sign(&claims("ses_a", Level::View, 2, NOW + 30 * DAY - 10));
    assert_eq!(
        decision(&mut app, &load(&late), NOW + 30 * DAY),
        D::Redirect
    );
    assert_eq!(decision(&mut app, &load("not a pass"), NOW), D::Redirect);
}

// Rule 10.

/// holes: `a_change_to_one_person_closed_everyone_s_socket`; teeth:
/// `check_16_catches_sockets_closed_at_a_larger_generation` and
/// `invariant_1_catches_a_waiting_socket_that_carries_messages`.
#[test]
fn rule_10_a_larger_generation_holds_sockets_and_renews_them_in_place() {
    let mut app = app_at(1);
    let ann = pass("ses_ann", 1);
    let bo = pass("ses_bo", 1);
    let sockets = [(1, socket(&ann)), (2, socket(&ann)), (3, socket(&bo))];
    let step = app.take(ToApp::Generation(generation(2, false)), &sockets, NOW);
    assert_eq!(step.sockets, vec![]);
    assert_eq!(
        step.send,
        vec![
            ToShell::GenerationKept { generation: 2 },
            renew(&ann, 2),
            renew(&bo, 2)
        ]
    );
    for (_, att) in &sockets {
        assert_eq!(app.socket(att, NOW + 1), (SocketState::Held, vec![]));
    }
    // Ann is renewed: her sockets go on. Bo lost access: his closes.
    let ann2 = pass("ses_ann", 2);
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: ann.clone(),
            generation: 2,
            renewed: Some(ann2.clone()),
        }),
        &sockets,
        NOW + 1,
    );
    assert_eq!(
        step.sockets,
        vec![
            SocketAction::Replace {
                socket: 1,
                attachment: socket(&ann2)
            },
            SocketAction::Replace {
                socket: 2,
                attachment: socket(&ann2)
            },
        ]
    );
    assert_eq!(
        app.socket(&socket(&ann2), NOW + 1),
        (
            SocketState::Live(Authority::Pass(claims("ses_ann", Level::View, 2, NOW))),
            vec![]
        )
    );
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: bo.clone(),
            generation: 2,
            renewed: None,
        }),
        &sockets,
        NOW + 1,
    );
    assert_eq!(
        step.sockets,
        vec![SocketAction::Close {
            socket: 3,
            why: Refusal::RenewalRefused
        }]
    );
}

/// A second change between a socket's ask and its answer: the socket
/// lives by the renewed pass and is held again.
#[test]
fn rule_10_a_renewed_socket_stale_again_is_held_again() {
    let mut app = app_at(2);
    let ann = pass("ses_ann", 1);
    let sockets = [(1, socket(&ann))];
    let _ = app.socket(&sockets[0].1, NOW);
    let _ = app.take(ToApp::Generation(generation(3, false)), &sockets, NOW);
    let ann2 = pass("ses_ann", 2);
    let step = app.take(
        ToApp::Renewed(Renewed {
            pass: ann.clone(),
            generation: 2,
            renewed: Some(ann2.clone()),
        }),
        &sockets,
        NOW,
    );
    assert_eq!(
        step.sockets,
        vec![SocketAction::Replace {
            socket: 1,
            attachment: socket(&ann2)
        }]
    );
    assert_eq!(step.send, vec![renew(&ann2, 3)]);
}

/// teeth: `check_15_catches_sockets_whose_wait_is_kept_in_memory` and
/// `check_15_catches_a_socket_whose_lost_ask_is_never_made_again`: an
/// object that wakes with its memory gone reads the wait from the socket.
#[test]
fn rule_10_an_object_waking_with_memory_gone_holds_and_asks_again() {
    let mut app = app_at(1);
    let ann = pass("ses_ann", 1);
    let sockets = [(1, socket(&ann))];
    let step = app.take(ToApp::Generation(generation(2, false)), &sockets, NOW);
    assert!(step.send.contains(&renew(&ann, 2)));
    // The ask is lost, and the object hibernates.
    let mut app = AppObject::wake(CLAX, replay(facts_at(1, false), &[&step]), NONCE + 1);
    assert_eq!(app.next_alarm(&sockets, NOW + 1), Some(NOW + 1));
    let alarm = app.alarm(&sockets, NOW + 1);
    assert_eq!(alarm.send, vec![renew(&ann, 2)]);
    assert_eq!(alarm.sockets, vec![]);
    assert_eq!(
        app.next_alarm(&sockets, NOW + 1),
        Some(NOW + 1 + ASK_AGAIN_S)
    );
    // Lost again: the alarm asks again.
    assert_eq!(
        app.alarm(&sockets, NOW + 1 + ASK_AGAIN_S).send,
        vec![renew(&ann, 2)]
    );
    // A frame arriving after a wake asks too.
    let mut woken = AppObject::wake(CLAX, app.facts().clone(), NONCE + 2);
    assert_eq!(
        woken.socket(&sockets[0].1, NOW + 2),
        (SocketState::Held, vec![renew(&ann, 2)])
    );
}

/// teeth: `invariant_2_catches_an_app_object_that_ignores_the_hard_limit`
/// and `check_10_catches_a_socket_that_outlives_its_session_s_expiry`.
#[test]
fn rule_10_the_alarm_closes_a_socket_at_the_hard_limit_and_at_expiry() {
    let mut app = app_at(1);
    let p = pass("ses_a", 1);
    let sockets = [(1, socket(&p))];
    assert_eq!(app.next_alarm(&sockets, NOW), Some(NOW + HARD_LIMIT_S + 1));
    assert_eq!(app.alarm(&sockets, NOW + HARD_LIMIT_S).sockets, vec![]);
    assert_eq!(
        app.alarm(&sockets, NOW + HARD_LIMIT_S + 1).sockets,
        vec![SocketAction::Close {
            socket: 1,
            why: Refusal::NotServed(NotServed::ProvedTooLongAgo)
        }]
    );
    let expires = NOW + 30 * DAY;
    let late = sign(&claims("ses_a", Level::View, 1, expires - 10));
    let sockets = [(2, socket(&late))];
    assert_eq!(app.next_alarm(&sockets, expires - 10), Some(expires));
    assert_eq!(
        app.alarm(&sockets, expires).sockets,
        vec![SocketAction::Close {
            socket: 2,
            why: Refusal::NotServed(NotServed::SessionExpired)
        }]
    );
}

/// Rule 10: each message a socket carries is judged against its session's
/// expiry and the hard limit, by the time alone, so an alarm that rings
/// late lets nothing through; an older generation is its check's to find.
#[test]
fn rule_10_a_socket_s_messages_lapse_at_the_hard_limit_and_at_expiry() {
    let app = app_at(2);
    let p = pass("ses_a", 2);
    assert_eq!(app.socket_lapsed(&socket(&p), NOW + HARD_LIMIT_S), None);
    assert_eq!(
        app.socket_lapsed(&socket(&p), NOW + HARD_LIMIT_S + 1),
        Some(Refusal::NotServed(NotServed::ProvedTooLongAgo))
    );
    let expires = NOW + 30 * DAY;
    let late = sign(&claims("ses_a", Level::View, 2, expires - 10));
    assert_eq!(app.socket_lapsed(&socket(&late), expires - 1), None);
    assert_eq!(
        app.socket_lapsed(&socket(&late), expires),
        Some(Refusal::NotServed(NotServed::SessionExpired))
    );
    let older = pass("ses_a", 1);
    assert_eq!(app.socket_lapsed(&socket(&older), NOW), None);
}

// Rule 12.

/// teeth: `check_9_catches_a_socket_that_takes_another_session_s_pass` and
/// `check_9_catches_a_socket_that_takes_an_older_pass_of_its_own_session`.
#[test]
fn rule_12_a_socket_takes_only_a_newer_pass_of_its_own_session() {
    let mut app = app_at(2);
    let old = socket(&pass("ses_a", 2));
    let newer = sign(&claims("ses_a", Level::View, 2, NOW + 30));
    assert_eq!(
        app.socket_newer_pass(&old, &newer, NOW + 30),
        Some(socket(&newer))
    );
    let higher = sign(&claims("ses_a", Level::Interact, 3, NOW));
    assert!(app.socket_newer_pass(&old, &higher, NOW).is_some());
    // Another session's, older, or one of a session known ended: not taken.
    assert_eq!(app.socket_newer_pass(&old, &pass("ses_b", 2), NOW), None);
    let older = sign(&claims("ses_a", Level::View, 2, NOW - 30));
    assert_eq!(app.socket_newer_pass(&old, &older, NOW), None);
    let lower = socket(&sign(&claims("ses_a", Level::Interact, 2, NOW)));
    assert_eq!(app.socket_newer_pass(&lower, &pass("ses_a", 2), NOW), None);
    let link = sign(&PassClaims::link(CLAX, Level::View, 2, NOW));
    assert_eq!(app.socket_newer_pass(&old, &link, NOW), None);
    let _ = app.take(ended("ses_a", NOW), NO_SOCKETS, NOW);
    assert_eq!(app.socket_newer_pass(&old, &newer, NOW + 30), None);
}

// The messages on the wire.

#[test]
fn the_messages_read_back_as_written() {
    let msgs = [
        ToApp::Generation(generation(4, true)),
        ToApp::GenerationAnswer(GenerationAnswer {
            nonce: 9,
            current: generation(4, false),
            ended: vec![EndedSession {
                session: "ses_a".into(),
                learned_at: NOW,
            }],
        }),
        ended("ses_a", NOW),
        ToApp::Renewed(Renewed {
            pass: "p".into(),
            generation: 4,
            renewed: None,
        }),
    ];
    for m in msgs {
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<ToApp>(&json).unwrap(), m, "{json}");
    }
    let json = serde_json::to_value(ToShell::GenerationKept { generation: 4 }).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "generation_kept", "generation": 4})
    );
    let bad = r#"{"type":"generation","generation":1,"open":false,"shell_key":"AAAA"}"#;
    assert!(serde_json::from_str::<ToApp>(bad).is_err());
}

// Authority: on whose behalf a request is served (rule 2).

/// The decisions a pass of an ended session can get at an open site, for
/// every kind of request: none carries its person or level.
#[test]
fn rule_2_no_decision_on_an_open_site_carries_an_ended_session_s_person_or_level() {
    let mut app = AppObject::wake(CLAX, facts_at(2, true), NONCE);
    let _ = app.take(ended("ses_a", NOW), NO_SOCKETS, NOW);
    let passes = [
        pass("ses_a", 2),
        pass("ses_a", 1),
        sign(&claims("ses_a", Level::Admin, 2, NOW)),
    ];
    for p in &passes {
        for needs in [Level::Public, Level::View, Level::Admin] {
            for page_load in [false, true] {
                let req = Request {
                    pass: Some(p),
                    needs,
                    page_load,
                };
                let (got, send) = app.decide(&req, NOW + 1);
                assert!(send.is_empty(), "{send:?}");
                let want = if needs == Level::Public {
                    Decision::Serve(Authority::Visitor)
                } else if page_load {
                    Decision::Redirect
                } else {
                    Decision::Refuse(Refusal::NotServed(NotServed::SessionEnded))
                };
                assert_eq!(got, want, "{needs:?} page load {page_load}");
            }
        }
        let mut s = socket(p);
        s.needs = Level::Public;
        assert_eq!(
            app.socket(&s, NOW + 1).0,
            SocketState::Close(Refusal::NotServed(NotServed::SessionEnded))
        );
    }
}

#[test]
fn rule_2_a_served_request_names_the_pass_s_claims() {
    let mut app = AppObject::wake(CLAX, facts_at(1, true), NONCE);
    let c = claims("ses_a", Level::Interact, 1, NOW);
    let signed = sign(&c);
    let req = Request {
        needs: Level::Public,
        ..read(&signed)
    };
    assert_eq!(app.decide(&req, NOW).0, Decision::Serve(Authority::Pass(c)));
}

/// On an open site, a refused renewal leaves a visitor's request; so does
/// a renewed pass that is itself refused.
#[test]
fn rule_2_a_refused_renewal_on_an_open_site_leaves_a_visitor() {
    let mut app = AppObject::wake(CLAX, facts_at(2, true), NONCE);
    let bo = pass("ses_bo", 1);
    for page_load in [false, true] {
        let req = Request {
            pass: Some(&bo),
            needs: Level::Public,
            page_load,
        };
        assert!(matches!(app.decide(&req, NOW).0, Decision::Wait(_)));
        let refused = Renewed {
            pass: bo.clone(),
            generation: 2,
            renewed: None,
        };
        assert_eq!(
            app.decide_renewed(&refused, &req, NOW).0,
            Decision::Serve(Authority::Visitor)
        );
        let mut other = claims("ses_bo", Level::View, 2, NOW);
        other.clax = "clax_2".into();
        let bad = Renewed {
            renewed: Some(sign(&other)),
            ..refused
        };
        assert_eq!(
            app.decide_renewed(&bad, &req, NOW).0,
            Decision::Serve(Authority::Visitor)
        );
        // A request a visitor may not make is refused.
        let write = Request {
            needs: Level::Interact,
            page_load: false,
            ..req
        };
        assert_eq!(
            app.decide_renewed(&bad, &write, NOW).0,
            Decision::Refuse(Refusal::Invalid(Refused::OtherClax))
        );
    }
}

#[test]
fn rule_2_a_served_renewal_names_the_renewed_pass_s_claims() {
    let mut app = app_at(2);
    let ann = pass("ses_ann", 1);
    let c = claims("ses_ann", Level::View, 2, NOW);
    let r = Renewed {
        pass: ann.clone(),
        generation: 2,
        renewed: Some(sign(&c)),
    };
    assert_eq!(
        app.decide_renewed(&r, &read(&ann), NOW).0,
        Decision::ServeRenewed {
            pass: sign(&c),
            claims: c
        }
    );
}

// Rule 11: a raised level works at once.

/// A request that needs more than its current pass carries has the pass
/// renewed in place; it is refused if the renewed pass is no higher, and
/// the same pass is not asked to be raised again for a while.
#[test]
fn rule_11_a_pass_too_low_for_a_request_is_renewed_in_place() {
    let mut app = app_at(2);
    let view = pass("ses_a", 2);
    let write = Request {
        needs: Level::Interact,
        ..read(&view)
    };
    let key = RenewalKey {
        pass: view.clone(),
        generation: 2,
    };
    assert_eq!(
        both(app.decide(&write, NOW)),
        (D::Wait(key.clone()), vec![renew(&view, 2)])
    );
    // Raised: served at once, by the renewed pass.
    let raised = sign(&claims("ses_a", Level::Interact, 2, NOW));
    let r = Renewed {
        pass: view.clone(),
        generation: 2,
        renewed: Some(raised.clone()),
    };
    let step = app.take(ToApp::Renewed(r.clone()), NO_SOCKETS, NOW + 1);
    assert_eq!(step.renewed.as_ref(), Some(&r));
    assert_eq!(
        d(app.decide_renewed(&r, &write, NOW + 1).0),
        D::Renewed(raised)
    );
    // Not raised: refused, and not asked again until the wait is over.
    let same = Renewed {
        renewed: Some(view.clone()),
        ..r
    };
    let _ = app.take(ToApp::Renewed(same.clone()), NO_SOCKETS, NOW + 2);
    assert_eq!(
        both(app.decide_renewed(&same, &write, NOW + 2)),
        (D::Refuse(Refusal::Level), vec![])
    );
    assert_eq!(
        both(app.decide(&write, NOW + 2 + LEVEL_ASK_AGAIN_S - 1)),
        (D::Refuse(Refusal::Level), vec![])
    );
    assert_eq!(
        both(app.decide(&write, NOW + 2 + LEVEL_ASK_AGAIN_S)),
        (D::Wait(key), vec![renew(&view, 2)])
    );
}

#[test]
fn rule_11_the_passes_it_remembers_asking_to_raise_are_bounded() {
    let mut app = app_at(1);
    for i in 0..(MAX_LEVEL_ASKS as i64 + 10) {
        let p = sign(&claims("ses_a", Level::View, 1, NOW - i));
        let r = Renewed {
            pass: p,
            generation: 1,
            renewed: None,
        };
        let _ = app.take(ToApp::Renewed(r), NO_SOCKETS, NOW);
    }
    assert_eq!(app.raised.len(), MAX_LEVEL_ASKS);
}

// Rule 11: a late refusal of an older generation.

/// A refusal asked at an older generation closes no socket (its own ask at
/// the current one decides it), and a request waiting on it is decided
/// again against the current generation.
#[test]
fn rule_11_a_late_refusal_of_an_older_generation_is_decided_again() {
    let mut app = app_at(2);
    let ann = pass("ses_ann", 1);
    let sockets = [(1, socket(&ann))];
    let (first, _) = app.decide(&read(&ann), NOW);
    assert!(matches!(first, Decision::Wait(_)));
    let _ = app.take(ToApp::Generation(generation(3, false)), &sockets, NOW);
    let late = Renewed {
        pass: ann.clone(),
        generation: 2,
        renewed: None,
    };
    let step = app.take(ToApp::Renewed(late.clone()), &sockets, NOW + 1);
    assert_eq!(step.sockets, vec![]);
    assert_eq!(app.socket(&sockets[0].1, NOW + 1).0, SocketState::Held);
    let (again, _) = app.decide_renewed(&late, &read(&ann), NOW + 1);
    assert_eq!(
        again,
        Decision::Wait(RenewalKey {
            pass: ann.clone(),
            generation: 3
        })
    );
    // A refusal at the current generation closes it.
    let now_refused = Renewed {
        generation: 3,
        ..late
    };
    let step = app.take(ToApp::Renewed(now_refused), &sockets, NOW + 1);
    assert_eq!(
        step.sockets,
        vec![SocketAction::Close {
            socket: 1,
            why: Refusal::RenewalRefused
        }]
    );
}

// Rule 10: visitors' sockets.

/// A visitor's socket, with no pass, lives while the site is open and
/// closes at a generation that closes it, after a wake with memory gone
/// too.
#[test]
fn rule_10_a_visitor_s_socket_lives_while_the_site_is_open() {
    let mut app = AppObject::wake(CLAX, facts_at(1, true), NONCE);
    let visitor = SocketAttachment {
        pass: None,
        needs: Level::Public,
    };
    let sockets = [(7, visitor.clone())];
    assert_eq!(
        app.socket(&visitor, NOW),
        (SocketState::Live(Authority::Visitor), vec![])
    );
    assert_eq!(app.next_alarm(&sockets, NOW), None);
    assert_eq!(
        app.socket_newer_pass(&visitor, &pass("ses_a", 1), NOW),
        None
    );
    let still_open = app.take(ToApp::Generation(generation(2, true)), &sockets, NOW);
    assert_eq!(still_open.sockets, vec![]);

    let closing = app.take(ToApp::Generation(generation(3, false)), &sockets, NOW);
    let closed = vec![SocketAction::Close {
        socket: 7,
        why: Refusal::NotOpen,
    }];
    assert_eq!(closing.sockets, closed);
    // Waking with memory gone, the socket still open: the alarm closes it.
    let mut woken = AppObject::wake(CLAX, app.facts().clone(), NONCE + 1);
    assert_eq!(woken.next_alarm(&sockets, NOW + 1), Some(NOW + 1));
    assert_eq!(woken.alarm(&sockets, NOW + 1).sockets, closed);
    // With no generation in storage it is held until one comes.
    let mut erased = AppObject::wake(CLAX, StoredFacts::default(), NONCE);
    assert_eq!(
        erased.socket(&visitor, NOW),
        (
            SocketState::Held,
            vec![ToShell::AskGeneration { nonce: NONCE }]
        )
    );
}

/// A socket whose pass is refused closes on an open site too; the page
/// reconnects as a visitor.
#[test]
fn rule_10_a_refused_pass_s_socket_closes_on_an_open_site() {
    let mut app = AppObject::wake(CLAX, facts_at(1, true), NONCE);
    let mut s = socket(&pass("ses_a", 1));
    s.needs = Level::Public;
    let sockets = [(1, s)];
    let step = app.take(ended("ses_a", NOW), &sockets, NOW);
    assert_eq!(
        step.sockets,
        vec![SocketAction::Close {
            socket: 1,
            why: Refusal::NotServed(NotServed::SessionEnded)
        }]
    );
}

#[test]
fn a_socket_attachment_reads_back_as_written() {
    for att in [
        socket("p"),
        SocketAttachment {
            pass: None,
            needs: Level::Public,
        },
    ] {
        let json = serde_json::to_string(&att).unwrap();
        assert_eq!(
            serde_json::from_str::<SocketAttachment>(&json).unwrap(),
            att
        );
    }
}
