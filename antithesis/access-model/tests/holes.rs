//! The spec's first draft (`first_draft()`) broke an invariant in each
//! scenario below; the shortest schedule the search finds is pinned. Each
//! rule added since is needed: with the design as written and the change
//! proposed for rule 11 (`proposed()`), and that one rule undone, the
//! breach is found again. With all of them, `hold.rs` finds none. Rule 11
//! as written (`Rules::default()`) leaves an admitted person refused
//! (check 8), pinned last.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::{Action, Level, Rules};
use common::*;

const DEPTH: usize = 7;

fn shortest(s: Scenario) -> access_model::search::Found {
    let o = s.run();
    assert!(o.complete);
    o.found
        .unwrap_or_else(|| panic!("{}: the first draft held", s.name))
}

fn still_breaks(s: Scenario, invariant: u8) {
    assert_eq!(shortest(s).violation.invariant, invariant);
}

/// The first draft's rule 7 raised the generation on every take of a
/// session-ended notice, so a notice delivered twice raised it twice
/// (invariant 3). The design as written raises none at a sign-out; with
/// the raise put back, raising it on each take brings the breach back.
#[test]
fn a_duplicated_sign_out_notice_raises_the_generation_twice() {
    let f = shortest(alone(sign_out(first_draft(), DEPTH)));
    assert_eq!(f.violation.invariant, 3);
    assert_eq!(
        f.schedule,
        vec![Action::SignOut { s: 0 }, Action::Duplicate { i: 0 }]
    );
    still_breaks(
        alone(sign_out(
            Rules {
                break_sign_out_raises_generation: true,
                break_sign_out_raises_each_time: true,
                ..proposed()
            },
            DEPTH,
        )),
        3,
    );
}

/// A sign-out that raises the generation, even once, refuses every other
/// session's pass that carries the old one and closes every socket at the
/// clax: the session's other tab, signed in on its own, is cut off
/// (check 6, the owner's decision that a sign-out touches only its own
/// session). It takes no fault: the sign-out, then its notice and the
/// raised generation delivered.
#[test]
fn a_sign_out_that_raises_the_generation_cuts_off_the_other_session() {
    for rules in [
        first_draft(),
        Rules {
            break_sign_out_raises_generation: true,
            ..proposed()
        },
    ] {
        let f = shortest(sign_out(rules, DEPTH));
        assert_eq!(f.violation.invariant, 6);
        assert_eq!(f.schedule, vec![Action::SignOut { s: 0 }]);
        assert!(f.after_heal);
    }
}

/// An app object whose storage is erased reads its largest generation as
/// none, and serves a pass issued before a change confirmed to have taken
/// access away (invariant 1).
#[test]
fn an_erased_app_object_serves_a_pass_a_confirmed_change_revoked() {
    let f = shortest(app_erased(first_draft(), DEPTH));
    assert_eq!(f.violation.invariant, 1);
    assert_eq!(
        f.schedule,
        vec![
            Action::Unshare { c: C, p: ANN },
            Action::Deliver { i: 0 },
            Action::WipeApp { c: C }
        ]
    );
    still_breaks(
        app_erased(
            Rules {
                break_app_reads_lost_generation_as_zero: true,
                ..proposed()
            },
            DEPTH,
        ),
        1,
    );
}

/// A shell object learns a person's rights only from rule 8's notices,
/// which go to the clax the gallery says the person can see, and only for
/// a lowering. A raise never reaches it; a lowering made before the
/// gallery shows a share never reaches it (invariant 5).
#[test]
fn a_person_s_rights_never_reach_a_shell_object() {
    let f = shortest(person_lowered(first_draft(), DEPTH));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![
            Action::LowerPerson { p: ANN },
            Action::RaisePerson { p: ANN }
        ]
    );

    let mut gallery_lag = person_lowered(first_draft(), DEPTH);
    gallery_lag.alphabet.retain(|a| {
        !matches!(
            a,
            Action::RaisePerson { .. } | Action::LowerPerson { p: ANN }
        )
    });
    let f = shortest(gallery_lag);
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![
            Action::LowerPerson { p: BO },
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit
            }
        ]
    );
    still_breaks(
        person_lowered(
            Rules {
                break_person_rights_by_gallery_only: true,
                ..proposed()
            },
            DEPTH,
        ),
        5,
    );
}

/// A shell object checks a first pass's ticket when the request arrives,
/// and hands the pass out when the instance's record comes back: a reply
/// delayed past the re-proof limit, then a sign-out whose notice has not
/// arrived, gives an ended session a pass proved an hour ago (invariant 2).
#[test]
fn a_first_pass_is_handed_out_after_the_re_proof_limit() {
    let f = shortest(first_pass_race(first_draft(), DEPTH));
    assert_eq!(f.violation.invariant, 2);
    assert_eq!(f.schedule.len(), 5);
    still_breaks(
        first_pass_race(
            Rules {
                break_first_pass_after_ticket_expires: true,
                ..proposed()
            },
            DEPTH,
        ),
        2,
    );
}

/// Rule 7 does not say that a shell keeps telling its app object of an
/// ended session until the app object has kept it, as rule 4 says of a
/// generation and rule 9 of a notice. Told once, a shell that takes the
/// notice, keeps the session as ended and crashes before it sends leaves
/// its app object serving the ended session until the hard limit
/// (invariant 5, once the faults stop), with nothing lost on the wire.
#[test]
fn an_ended_session_told_once_and_lost_is_served() {
    let f = shortest(sign_out(
        Rules {
            break_app_told_once: true,
            ..proposed()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![Action::SignOut { s: 0 }, Action::DeliverThenCrash { i: 0 }]
    );
}

/// Rule 7 does not say what an app object with no generation in storage
/// does with an ended session, and rule 3 says it ignores generations sent
/// to it. If it ignores the ended session too, yet acknowledges it, a
/// session that ends between its question and the answer is never kept:
/// the shell answers the question, then takes the notice and tells the
/// app object, which has not yet taken the answer.
#[test]
fn an_erased_app_object_that_ignores_an_ended_session_serves_it() {
    let f = shortest(erased_after_sign_out(
        Rules {
            break_erased_app_ignores_ended: true,
            ..proposed()
        },
        DEPTH + 1,
    ));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![
            Action::SignOut { s: 0 },
            Action::WipeApp { c: C },
            Action::Deliver { i: 0 },
            Action::Deliver { i: 1 },
            Action::Deliver { i: 2 },
        ]
    );
}

/// Rule 11 starts a re-proof only for a pass proved more than the re-proof
/// limit ago (a page load in a tab of its own) or before that limit (a
/// framed page's shell page). A pass refused for any other reason is not
/// re-proved: one with a smaller generation than the app object's, after
/// any change that raises it, even one that takes nothing from its holder
/// (opening the site to the world, turning the link off and on, another
/// person's removal); one whose session was extended past the expiry it
/// carries. Its holder, admitted with a live session or by a link that is
/// on, loads a page and is refused until the re-proof limit passes
/// (check 8). Each needs one or two steps and no fault.
#[test]
fn rule_11_leaves_an_admitted_person_refused() {
    let f = shortest(app_erased(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 8);
    assert_eq!(f.schedule, vec![Action::Open { c: C }]);
    assert!(f.violation.what.contains("(framed)"), "{f}");

    let f = shortest(expiry(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 8);
    assert_eq!(
        f.schedule,
        vec![Action::Extend { s: 1 }, Action::Advance { minutes: 30 }]
    );
    assert!(f.violation.what.starts_with("browser 1,"), "{f}");

    let f = shortest(link(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 8);
    assert_eq!(
        f.schedule,
        vec![Action::LinkOff { c: C }, Action::LinkOn { c: C }]
    );
}
