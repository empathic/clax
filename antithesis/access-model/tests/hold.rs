//! With every proposed fix on, no schedule within the bounds breaks an
//! invariant: every scenario searched breadth first, and seeded random
//! walks over every action. `DEPTH` and `WALKS` raise the bounds.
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
    holds(share_removed(fixed(), depth()));
}

#[test]
fn site_opened_and_closed() {
    holds(open_close(fixed(), depth() + 2));
}

#[test]
fn one_of_two_sessions_signs_out() {
    holds(sign_out(fixed(), depth()));
}

#[test]
fn first_pass_races_a_sign_out() {
    holds(first_pass_race(fixed(), depth() + 1));
}

#[test]
fn person_lowered_around_a_share() {
    holds(person_lowered(fixed(), depth()));
}

#[test]
fn app_object_erased() {
    holds(app_erased(fixed(), depth() + 1));
}

#[test]
fn random_walks() {
    let walks: u64 = std::env::var("WALKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3000);
    let (w, a) = everything(fixed());
    for seed in 0..walks {
        if let Err(f) = search::walk(&w, &a, seed, 80, 8) {
            panic!("seed {seed}: {f}");
        }
    }
    eprintln!(
        "random walks: {walks} seeds of 80 steps, faults about one step in 8: none broke an invariant"
    );
}
