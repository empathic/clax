//! The design as written (`Rules::default()`) breaks no invariant and no
//! promise of checks 6 to 22 within the bounds: every scenario
//! searched breadth first, and seeded random walks over every action.
//! `DEPTH` and `WALKS` raise the bounds.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::{Rules, search};
use common::*;

fn depth() -> usize {
    std::env::var("DEPTH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(7)
}

fn holds(s: Scenario) {
    let o = s.run();
    assert!(o.complete, "{}: the search stopped early", s.name);
    if let Some(f) = o.found {
        panic!("{}: {f}", s.name);
    }
}

#[test]
fn share_removed_and_re_added() {
    holds(share_removed(Rules::default(), depth()));
}

#[test]
fn site_opened_and_closed() {
    holds(open_close(Rules::default(), depth() + 2));
}

#[test]
fn one_of_two_sessions_signs_out() {
    holds(sign_out(Rules::default(), depth()));
}

#[test]
fn first_pass_races_a_sign_out() {
    holds(first_pass_race(Rules::default(), depth() + 1));
}

#[test]
fn person_lowered_around_a_share() {
    holds(person_lowered(Rules::default(), depth()));
}

#[test]
fn app_object_erased() {
    holds(app_erased(Rules::default(), depth() + 1));
}

#[test]
fn a_sign_out_around_an_erased_app_object() {
    holds(erased_after_sign_out(Rules::default(), depth() + 1));
}

#[test]
fn a_session_extended_signed_out_and_expiring() {
    holds(expiry(Rules::default(), depth()));
}

#[test]
fn the_link_turned_off_and_on_again() {
    holds(link(Rules::default(), depth() + 1));
}

#[test]
fn passes_presented_on_an_open_socket() {
    holds(socket_passes(Rules::default(), depth()));
}

#[test]
fn passes_renewed_in_place_as_shares_change() {
    holds(renewal(Rules::default(), depth()));
}

#[test]
fn a_maker_taken_down_and_reinstated() {
    holds(maker(Rules::default(), depth()));
}

#[test]
fn the_instance_s_replica() {
    holds(replica(Rules::default(), depth()));
}

#[test]
fn a_refused_pass_on_an_open_site_and_a_raised_level() {
    holds(visitor(Rules::default(), depth()));
}

#[test]
fn sockets_renewed_in_place() {
    holds(sockets_renewed(Rules::default(), depth()));
}

#[test]
fn the_hand_off_with_every_code_read() {
    holds(handoff(Rules::default(), depth()));
}

#[test]
fn held_sockets_4401_and_the_background_re_proof() {
    holds(room(Rules::default(), depth()));
}

#[test]
fn random_walks() {
    let walks: u64 = std::env::var("WALKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let (w, a) = everything(Rules::default());
    for seed in 0..walks {
        if let Err(f) = search::walk(&w, &a, seed, 80, 8) {
            panic!("seed {seed}: {f}");
        }
    }
    eprintln!(
        "random walks: {walks} seeds of 80 steps, faults about one step in 8: none broke an invariant"
    );
}
