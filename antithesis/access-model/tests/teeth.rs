//! Each check catches a broken rule: from the design as written
//! (`Rules::default()`), breaking
//! one rule on purpose makes the search find a breach of the invariant, or
//! of checks 6 and 7, that the rule protects.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::{Action, Rules};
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
fn invariant_1_catches_a_waiting_socket_that_carries_messages() {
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

#[test]
fn check_8_catches_a_tab_of_its_own_never_redirected() {
    caught(
        sign_out(
            Rules {
                break_load_never_redirects: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        8,
    );
}

#[test]
fn check_11_catches_a_renewal_in_place_that_ignores_the_record() {
    caught(
        renewal(
            Rules {
                break_renew_in_place_ignores_record: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        11,
    );
}

#[test]
fn check_11_catches_a_renewal_in_place_of_a_session_known_ended() {
    let mut s = renewal(
        Rules {
            break_renew_in_place_ignores_session: true,
            ..Rules::default()
        },
        DEPTH,
    );
    s.alphabet.push(Action::SignOut { s: 1 });
    s.alphabet.push(Action::InstanceAlarm);
    caught(s, 11);
}

#[test]
fn check_12_catches_an_app_object_that_does_not_renew_in_place() {
    caught(
        renewal(
            Rules {
                break_no_renewal_in_place: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        12,
    );
}

/// A second change lands between the ask and the answer.
#[test]
fn invariant_1_catches_a_renewed_pass_served_by_the_answer_alone() {
    caught(
        renewal(
            Rules {
                break_app_serves_answer_unchecked: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn invariant_1_catches_a_takedown_that_raises_no_generation() {
    caught(
        maker(
            Rules {
                break_takedown_without_raise: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn check_14_catches_a_replica_ordered_by_generation() {
    caught(
        replica(
            Rules {
                break_replica_by_generation: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        14,
    );
}

#[test]
fn check_9_catches_a_socket_that_takes_another_session_s_pass() {
    caught(
        socket_passes(
            Rules {
                break_socket_takes_any_pass: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        9,
    );
}

#[test]
fn check_9_catches_a_socket_that_takes_an_older_pass_of_its_own_session() {
    let mut s = socket_passes(
        Rules {
            break_socket_takes_any_pass: true,
            ..Rules::default()
        },
        DEPTH,
    );
    s.alphabet
        .retain(|a| !matches!(a, Action::SocketRenew { from, .. } if *from != ANN_0));
    let f = s.run().found.expect("the broken rule went unseen");
    assert_eq!(f.violation.invariant, 9, "{f}");
    assert!(f.violation.what.contains("older"), "{f}");
}

#[test]
fn check_10_catches_an_app_object_that_ignores_expiry() {
    caught(
        expiry(
            Rules {
                break_app_ignores_expiry: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        10,
    );
}

#[test]
fn check_10_catches_a_socket_that_outlives_its_session_s_expiry() {
    caught(
        expiry(
            Rules {
                break_socket_outlives_expiry: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        10,
    );
}

#[test]
fn invariant_1_catches_a_link_turned_off_without_raising_the_generation() {
    caught(
        link(
            Rules {
                break_link_off_without_raise: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn check_15_catches_sockets_whose_wait_is_kept_in_memory() {
    caught(
        sockets_renewed(
            Rules {
                break_socket_wait_in_memory: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        15,
    );
}

#[test]
fn check_15_catches_a_socket_whose_lost_ask_is_never_made_again() {
    caught(
        sockets_renewed(
            Rules {
                break_asks_once: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        15,
    );
}

#[test]
fn check_16_catches_sockets_closed_at_a_larger_generation() {
    caught(
        sockets_renewed(
            Rules {
                break_sockets_close_on_generation: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        16,
    );
}

#[test]
fn invariants_1_and_7_catch_a_visitor_credited_to_the_pass_s_person() {
    let rules = Rules {
        break_visitor_keeps_identity: true,
        ..Rules::default()
    };
    caught(visitor(rules, DEPTH), 1);
    let mut signed_out = visitor(rules, DEPTH);
    signed_out
        .alphabet
        .retain(|a| !matches!(a, Action::Unshare { .. }));
    caught(signed_out, 7);
}

#[test]
fn check_17_catches_a_refused_pass_refused_on_an_open_site() {
    caught(
        visitor(
            Rules {
                break_refused_pass_not_visitor: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        17,
    );
}

#[test]
fn invariant_1_catches_a_visitor_socket_that_outlives_closing_the_site() {
    caught(
        visitor(
            Rules {
                break_visitor_sockets_outlive_close: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

#[test]
fn check_12_catches_a_write_with_no_renewal_for_a_raised_level() {
    caught(
        visitor(
            Rules {
                break_no_level_renewal: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        12,
    );
}

/// A refusal the app object keeps leaves the socket waiting (check 15)
/// and, with no socket, a person let back in refused by their pass
/// (check 12).
#[test]
fn checks_12_and_15_catch_an_app_object_that_keeps_a_refusal() {
    let rules = Rules {
        break_app_caches_refusal: true,
        ..Rules::default()
    };
    caught(visitor(rules, DEPTH), 15);
    let mut no_socket = visitor(rules, DEPTH);
    no_socket.start.apps[C as usize].sockets.clear();
    no_socket
        .alphabet
        .retain(|a| !matches!(a, Action::OpenSocket { .. } | Action::SocketSend { .. }));
    caught(no_socket, 12);
}

#[test]
fn check_19_catches_a_site_that_sets_a_code_s_pass_without_the_state_cookie() {
    caught(
        handoff(
            Rules {
                break_site_ignores_state: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        19,
    );
}

#[test]
fn check_20_catches_a_code_that_is_not_spent() {
    caught(
        handoff(
            Rules {
                break_code_reusable: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        20,
    );
}

#[test]
fn check_20_catches_a_code_redeemed_past_its_life() {
    caught(
        handoff(
            Rules {
                break_code_outlives_life: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        20,
    );
}

#[test]
fn check_21_catches_a_held_socket_never_given_up() {
    caught(
        room(
            Rules {
                break_held_never_gives_up: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        21,
    );
}
