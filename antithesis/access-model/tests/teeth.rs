//! Each check catches a broken rule: from the design as written, breaking
//! one rule on purpose makes the search find a breach of the invariant, or
//! of checks 6 and 7, that the rule protects.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::Rules;
use common::*;

const DEPTH: usize = 7;

fn caught(s: Scenario, invariant: u8) {
    let o = s.run();
    let f = o
        .found
        .unwrap_or_else(|| panic!("{}: the broken rule went unseen", s.name));
    assert_eq!(f.violation.invariant, invariant, "{}: {f}", s.name);
}

#[test]
fn invariant_1_catches_an_app_object_that_takes_a_smaller_generation() {
    caught(
        open_close(
            Rules {
                break_app_takes_any_generation: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn invariant_1_catches_sockets_left_open_on_a_larger_generation() {
    caught(
        share_removed(
            Rules {
                break_sockets_stay_open: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn invariant_2_catches_an_app_object_that_ignores_the_hard_limit() {
    caught(
        sign_out(
            Rules {
                break_app_ignores_hard_limit: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        2,
    );
}

#[test]
fn invariant_2_catches_a_renewal_that_ignores_the_re_proof_limit() {
    caught(
        sign_out(
            Rules {
                break_renew_ignores_reproof: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        2,
    );
}

#[test]
fn invariant_3_catches_a_shell_that_takes_an_older_revision() {
    caught(
        person_lowered(
            Rules {
                break_shell_ignores_revision: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        3,
    );
}

#[test]
fn invariant_3_catches_a_sign_out_notice_that_raises_each_time() {
    caught(
        alone(sign_out(
            Rules {
                break_sign_out_raises_generation: true,
                break_sign_out_raises_each_time: true,
                ..Rules::default()
            },
            DEPTH,
        )),
        3,
    );
}

#[test]
fn invariant_4_catches_an_app_object_that_asks_the_instance() {
    caught(
        share_removed(
            Rules {
                break_app_asks_instance: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        4,
    );
}

#[test]
fn check_6_catches_a_sign_out_that_ends_the_person_s_other_session() {
    caught(
        sign_out(
            Rules {
                break_ended_by_person: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        6,
    );
}

#[test]
fn check_6_catches_a_sign_out_that_raises_the_generation() {
    caught(
        sign_out(
            Rules {
                break_sign_out_raises_generation: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        6,
    );
}

/// The notice reaches the app object at the hard limit, which it takes as
/// past, so it never keeps the session.
#[test]
fn invariant_5_catches_an_app_object_that_forgets_an_ended_session_at_the_hard_limit() {
    caught(
        sign_out(
            Rules {
                break_app_forgets_at_hard_limit: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        5,
    );
}

#[test]
fn check_7_catches_an_answer_to_an_erased_app_object_without_the_ended_sessions() {
    caught(
        erased_after_sign_out(
            Rules {
                break_reply_omits_ended: true,
                ..Rules::default()
            },
            DEPTH + 1,
        ),
        7,
    );
}

#[test]
fn invariant_5_catches_opening_the_site_without_raising_the_generation() {
    caught(
        open_close(
            Rules {
                break_open_without_raise: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        5,
    );
}
