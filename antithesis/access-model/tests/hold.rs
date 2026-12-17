//! The design as written, with the one wording `proposed()` names, breaks no
//! invariant and no
//! promise of checks 6 to 18 within the bounds: every scenario
//! searched breadth first, and seeded random walks over every action.
//! `DEPTH` and `WALKS` raise the bounds.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::search;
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
    holds(share_removed(proposed(), depth()));
}

#[test]
fn site_opened_and_closed() {
    holds(open_close(proposed(), depth() + 2));
}

#[test]
fn one_of_two_sessions_signs_out() {
    holds(sign_out(proposed(), depth()));
}

#[test]
fn first_pass_races_a_sign_out() {
    holds(first_pass_race(proposed(), depth() + 1));
}

#[test]
fn person_lowered_around_a_share() {
    holds(person_lowered(proposed(), depth()));
}

#[test]
fn app_object_erased() {
    holds(app_erased(proposed(), depth() + 1));
}

#[test]
fn a_sign_out_around_an_erased_app_object() {
    holds(erased_after_sign_out(proposed(), depth() + 1));
}

#[test]
fn a_session_extended_signed_out_and_expiring() {
    holds(expiry(proposed(), depth()));
}

#[test]
fn the_link_turned_off_and_on_again() {
    holds(link(proposed(), depth() + 1));
}

#[test]
fn passes_presented_on_an_open_socket() {
    holds(socket_passes(proposed(), depth()));
}

#[test]
fn passes_renewed_in_place_as_shares_change() {
    holds(renewal(proposed(), depth()));
}

#[test]
fn a_maker_taken_down_and_reinstated() {
    holds(maker(proposed(), depth()));
}

#[test]
fn the_instance_s_replica() {
    holds(replica(proposed(), depth()));
}

#[test]
fn a_refused_pass_on_an_open_site_and_a_raised_level() {
    holds(visitor(proposed(), depth()));
}

#[test]
fn sockets_renewed_in_place() {
    holds(sockets_renewed(proposed(), depth()));
}

#[test]
fn random_walks() {
    let walks: u64 = std::env::var("WALKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let (w, a) = everything(proposed());
    for seed in 0..walks {
        if let Err(f) = search::walk(&w, &a, seed, 80, 8) {
            panic!("seed {seed}: {f}");
        }
    }
    eprintln!(
        "random walks: {walks} seeds of 80 steps, faults about one step in 8: none broke an invariant"
    );
}
