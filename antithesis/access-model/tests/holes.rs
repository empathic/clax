//! The design as written (`Rules::default()`) breaks an invariant in each
//! scenario below; the shortest schedule the search finds is pinned. Each
//! proposed rule change is needed: with every other one on and it off, the
//! breach is still found. With all of them on, `hold.rs` finds none.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::{Action, Level, Rules};
use common::*;

const DEPTH: usize = 7;

fn shortest(s: Scenario) -> access_model::search::Found {
    let o = s.run();
    assert!(o.complete);
    o.found
        .unwrap_or_else(|| panic!("{}: the design as written held", s.name))
}

fn still_breaks(s: Scenario, invariant: u8) {
    assert_eq!(shortest(s).violation.invariant, invariant);
}

/// Rule 7 raises the generation on every take of a session-ended notice,
/// so a notice delivered twice raises it twice (invariant 3), and every
/// pass at the clax is refused once more.
#[test]
fn a_duplicated_sign_out_notice_raises_the_generation_twice() {
    let f = shortest(sign_out(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 3);
    assert_eq!(
        f.schedule,
        vec![Action::SignOut { s: 0 }, Action::Duplicate { i: 0 }]
    );
    still_breaks(
        sign_out(
            Rules {
                fix_notice_once: false,
                ..fixed()
            },
            DEPTH,
        ),
        3,
    );
}

/// An app object whose storage is erased reads its largest generation as
/// none, and serves a pass issued before a change confirmed to have taken
/// access away (invariant 1).
#[test]
fn an_erased_app_object_serves_a_pass_a_confirmed_change_revoked() {
    let f = shortest(app_erased(Rules::default(), DEPTH));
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
                fix_app_pulls_generation: false,
                ..fixed()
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
    let f = shortest(person_lowered(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![
            Action::LowerPerson { p: ANN },
            Action::RaisePerson { p: ANN }
        ]
    );

    let mut gallery_lag = person_lowered(Rules::default(), DEPTH);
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
                fix_person_rights_travel: false,
                ..fixed()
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
    let f = shortest(first_pass_race(Rules::default(), DEPTH));
    assert_eq!(f.violation.invariant, 2);
    assert_eq!(f.schedule.len(), 5);
    still_breaks(
        first_pass_race(
            Rules {
                fix_first_pass_ticket_fresh: false,
                ..fixed()
            },
            DEPTH,
        ),
        2,
    );
}
