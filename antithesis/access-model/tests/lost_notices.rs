//! What a sign-out costs when every notice it owes is lost, for a page
//! framed by the instance (which renews with a fresh ticket) and for a tab
//! of its own (which cannot fetch one); that a sign-out whose notice
//! arrives costs every other session at the clax nothing; and how long the
//! app object keeps an ended session. The design as written.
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

/// Opens a socket for each of Ann's two sessions and Bo's, at time 0, then
/// lets two hours pass: past the re-proof limit, so a tab of its own could
/// not renew without a ticket.
fn three_sockets_two_hours_on() -> World {
    let mut w = shared_with_ann();
    load(&mut w, ANN_1);
    load(&mut w, ANN_0);
    load(&mut w, BO_2);
    for b in [ANN_0, ANN_1, BO_2] {
        ok(&mut w, Action::OpenSocket { b, c: C });
    }
    assert_eq!(w.apps[C as usize].sockets.len(), 3);
    ok(&mut w, Action::Advance { minutes: 120 });
    w
}

fn sockets_of(w: &World) -> Vec<u8> {
    w.apps[C as usize].sockets.iter().map(|(b, _)| *b).collect()
}

/// Bo's sign-out refuses Bo's pass and closes Bo's socket, and nothing of
/// Ann's: her tab of its own, proved past the re-proof limit, is still
/// served and keeps its socket.
#[test]
fn another_person_s_sign_out_leaves_every_other_session_alone() {
    let mut w = three_sockets_two_hours_on();
    let generation = w.apps[C as usize].generation;
    ok(&mut w, Action::SignOut { s: 2 });
    settle(&mut w);
    assert_eq!(w.apps[C as usize].generation, generation);
    assert_eq!(sockets_of(&w), vec![ANN_0, ANN_1]);
    assert!(!served(&mut w, BO_2));
    assert!(served(&mut w, ANN_0));
    assert!(served(&mut w, ANN_1));
}

/// The same holds for the signing-out person's other session.
#[test]
fn a_sign_out_leaves_the_person_s_other_session_alone() {
    let mut w = three_sockets_two_hours_on();
    ok(&mut w, Action::SignOut { s: 0 });
    settle(&mut w);
    assert_eq!(sockets_of(&w), vec![ANN_1, BO_2]);
    assert!(!served(&mut w, ANN_0));
    assert!(served(&mut w, ANN_1));
    assert!(served(&mut w, BO_2));
}

/// The app object keeps an ended session until the hard limit has passed
/// since the shell learned of it, then forgets it; by then every pass of
/// the session is past the hard limit.
#[test]
fn the_app_object_forgets_an_ended_session_once_the_hard_limit_has_passed() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_0);
    ok(&mut w, Action::SignOut { s: 0 });
    settle(&mut w);
    ok(&mut w, Action::Advance { minutes: HARD });
    assert!(w.apps[C as usize].ended.contains_key(&0));
    assert!(!served(&mut w, ANN_0));
    ok(&mut w, Action::Advance { minutes: 1 });
    assert!(w.apps[C as usize].ended.is_empty());
    assert!(!served(&mut w, ANN_0));
}

/// Rule 11 renews in place only within the re-proof limit. A tab of its
/// own proved longer ago is served until the hard limit while its
/// generation is current; once any change raises the generation (here
/// Bo's removal), its requests are refused, its renewal in place refused
/// by rule 5, until it loads a page, which is redirected and re-proves.
#[test]
fn a_change_interrupts_a_tab_of_its_own_past_the_re_proof_limit_until_it_loads_a_page() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_1);
    ok(
        &mut w,
        Action::Advance {
            minutes: REPROOF + 1,
        },
    );
    assert!(served(&mut w, ANN_1));
    ok(&mut w, Action::Unshare { c: C, p: BO });
    settle(&mut w);
    assert!(!served(&mut w, ANN_1));
    settle(&mut w);
    assert!(!served(&mut w, ANN_1));
    load(&mut w, ANN_1);
    assert!(served(&mut w, ANN_1));
}

/// Within the re-proof limit the same change refuses nothing once the
/// renewal's answer arrives: the request is served by the renewed pass.
#[test]
fn a_change_interrupts_no_one_within_the_re_proof_limit() {
    let mut w = shared_with_ann();
    load(&mut w, ANN_1);
    ok(&mut w, Action::Advance { minutes: REPROOF });
    ok(&mut w, Action::Unshare { c: C, p: BO });
    settle(&mut w);
    assert!(
        !served(&mut w, ANN_1),
        "the first request waits for its renewal"
    );
    settle(&mut w);
    assert!(served(&mut w, ANN_1));
}
