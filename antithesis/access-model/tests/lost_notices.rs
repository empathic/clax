//! What a sign-out costs when every notice it owes is lost, for a page
//! framed by the instance (which renews with a fresh ticket) and for a tab
//! of its own (which cannot fetch one), and what a sign-out costs everyone
//! else at the clax when its notice arrives. The design as written.
#![warn(clippy::disallowed_methods)]

mod common;
use access_model::{Action, HARD, Level, Msg, Pick, REPROOF, Rules, Time, World};
use common::*;

/// Delivers everything in flight, dropping every notice; fires no alarm.
fn deliver_losing_notices(w: &mut World) {
    while !w.net.is_empty() {
        let i = w
            .net
            .iter()
            .position(|m| matches!(m, Msg::Ended { .. } | Msg::Person { .. }));
        let a = match i {
            Some(i) => Action::Drop { i: i as u8 },
            None => Action::Deliver { i: 0 },
        };
        ok(w, a);
    }
}

fn served(w: &mut World, b: u8) -> bool {
    w.request(b, C, Pick::Latest, false)
        .unwrap_or_else(|e| panic!("{e:?}"))
}

/// Runs a browser every five minutes after a sign-out with every notice
/// lost: it tries to renew (with a ticket if `framed`) and to load a page.
/// Returns the last time a pass was issued to it and the last time it was
/// served.
fn after_sign_out(w: &mut World, b: u8, framed: bool, until: Time) -> (Time, Time) {
    let (mut renewed, mut last_served) = (0, 0);
    while w.now < until {
        ok(w, Action::Advance { minutes: 5 });
        if framed {
            ok(w, Action::GetTicket { b });
            deliver_losing_notices(w);
        }
        let before = w.browsers[b as usize].passes.last().copied();
        ok(
            w,
            Action::AskPass {
                b,
                c: C,
                ticket: framed,
                old: true,
            },
        );
        deliver_losing_notices(w);
        if w.browsers[b as usize].passes.last().copied() != before {
            renewed = w.now;
        }
        if served(w, b) {
            last_served = w.now;
        }
    }
    (renewed, last_served)
}

fn shared_with_ann() -> World {
    let mut w = world(Rules::default());
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: BO,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    w
}

#[test]
fn a_framed_page_is_served_for_a_day_after_a_sign_out_whose_notices_are_lost() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_0);
    while w.now < 60 {
        ok(&mut w, Action::Advance { minutes: 5 });
        load(&mut w, ANN_0);
    }
    let proved = w.browsers[ANN_0 as usize].passes.last().unwrap().proved;
    assert_eq!(proved, 60);
    ok(&mut w, Action::SignOut { s: 0 });
    let (renewed, last_served) = after_sign_out(&mut w, ANN_0, true, 3000);
    eprintln!(
        "framed page: signed out at 60, last renewed at {renewed}, last served at {last_served}"
    );
    assert_eq!(renewed, proved + REPROOF);
    assert_eq!(last_served, proved + HARD);
}

#[test]
fn a_tab_of_its_own_is_served_for_a_day_after_a_sign_out_whose_notices_are_lost() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_1);
    ok(&mut w, Action::Advance { minutes: 10 });
    ok(&mut w, Action::SignOut { s: 1 });
    let (renewed, last_served) = after_sign_out(&mut w, ANN_1, false, 3000);
    eprintln!(
        "tab of its own: proved at 0, signed out at 10, last renewed at {renewed}, last served at {last_served}"
    );
    assert_eq!(renewed, REPROOF);
    assert_eq!(last_served, HARD);
}

#[test]
fn a_sign_out_whose_notice_arrives_is_refused_at_once() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_0);
    ok(&mut w, Action::Advance { minutes: 60 });
    ok(&mut w, Action::SignOut { s: 0 });
    settle(&mut w);
    assert!(!served(&mut w, ANN_0));
    load(&mut w, ANN_0);
    assert!(!served(&mut w, ANN_0));
}

/// Bo's sign-out raises the clax's generation: Ann's tab of its own,
/// proved more than the re-proof limit ago, is refused and cannot renew
/// until it reloads, and Ann's socket is closed.
#[test]
fn another_person_s_sign_out_cuts_a_tab_of_its_own_and_every_socket() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_1);
    load(&mut w, ANN_0);
    load(&mut w, BO_2);
    ok(&mut w, Action::OpenSocket { b: ANN_0, c: C });
    assert_eq!(w.apps[C as usize].sockets.len(), 1);
    ok(&mut w, Action::Advance { minutes: 120 });
    assert!(served(&mut w, ANN_1));
    ok(&mut w, Action::SignOut { s: 2 });
    settle(&mut w);
    assert!(w.apps[C as usize].sockets.is_empty());
    assert!(!served(&mut w, ANN_1));
    ok(
        &mut w,
        Action::AskPass {
            b: ANN_1,
            c: C,
            ticket: false,
            old: true,
        },
    );
    settle(&mut w);
    assert!(
        !served(&mut w, ANN_1),
        "renewed without a ticket past the re-proof limit"
    );
    load(&mut w, ANN_1);
    assert!(served(&mut w, ANN_1));
}
