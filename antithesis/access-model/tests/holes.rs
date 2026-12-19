//! The spec's first draft (`first_draft()`) broke an invariant in each
//! scenario below; the shortest schedule the search finds is pinned. Each
//! rule added since is needed: with the design as written
//! (`Rules::default()`) and that one rule undone, the
//! breach is found again. With all of them, `hold.rs` finds none. The
//! breaches of the spec's earlier wordings of rules 10, 11 and 13 and the
//! replica are pinned last, each put back by one switch.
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
                ..Rules::default()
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
            ..Rules::default()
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
                ..Rules::default()
            },
            DEPTH,
        ),
        1,
    );
}

/// A shell object learns a person's rights only from rule 8's notices,
/// which go to the clax the gallery says the person can see, and only for
/// a lowering. A raise never reaches it, so the raised person's write is
/// never served (check 12); a lowering made before the gallery shows a
/// share never reaches it (invariant 5).
#[test]
fn a_person_s_rights_never_reach_a_shell_object() {
    let f = shortest(person_lowered(first_draft(), DEPTH));
    assert_eq!(f.violation.invariant, 12);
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
                ..Rules::default()
            },
            DEPTH,
        ),
        12,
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
                ..Rules::default()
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
            ..Rules::default()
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
            ..Rules::default()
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

/// Rule 11's app object "asks once for a given pass and generation". An
/// ask that is lost (or whose answer is, or whose shell crashes) is never
/// made again, so a person still admitted, whose pass was proved within
/// the re-proof limit, has every later request refused once faults stop
/// (check 12): here Ann's tab of its own after Bo's removal.
#[test]
fn rule_11_asks_once_and_a_lost_ask_is_never_made_again() {
    let f = shortest(renewal(
        Rules {
            break_asks_once: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 12);
    assert_eq!(
        f.schedule,
        vec![
            Action::Unshare { c: C, p: BO },
            Action::Deliver { i: 0 },
            Action::Load { b: ANN_1, c: C },
            Action::Drop { i: 2 },
        ]
    );
    still_breaks(
        renewal(
            Rules {
                break_asks_once: true,
                ..Rules::default()
            },
            DEPTH,
        ),
        12,
    );
}

/// Rule 10 as first written closed every socket whose pass carries a
/// smaller generation when the app object took a larger one: a change to
/// one person's access closed everyone's socket (check 16).
#[test]
fn a_change_to_one_person_closed_everyone_s_socket() {
    let f = shortest(sockets_renewed(
        Rules {
            break_sockets_close_on_generation: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 16);
    assert_eq!(f.schedule, vec![Action::Unshare { c: C, p: BO }]);
    assert!(f.after_heal);
}

/// Rule 13 raises the generation when a maker is taken down, carrying
/// "not open to the world" to the app object, and raises none when the
/// maker is reinstated: an open site stays closed at its app object
/// (invariant 5).
#[test]
fn rule_13_leaves_an_open_site_closed_after_its_maker_is_reinstated() {
    let f = shortest(maker(
        Rules {
            break_reinstate_without_raise: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(
        f.schedule,
        vec![
            Action::LowerPerson { p: MAKER },
            Action::RaisePerson { p: MAKER }
        ]
    );
}

/// Rule 13's notice and rule 8's carry the same revision to the maker's
/// clax. A shell that keeps one revision per person, as rule 8's "ignores
/// a revision no larger than the one it holds" can be read, ignores
/// whichever comes second: rule 8's first, the clax is never taken down
/// (invariant 5).
#[test]
fn rule_13_read_with_one_revision_per_person_never_takes_the_clax_down() {
    let f = shortest(maker(
        Rules {
            break_maker_shares_revision_slot: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 5);
    assert_eq!(f.schedule, vec![Action::LowerPerson { p: MAKER }]);
}

/// "The larger generation wins" does not order two changes that raise no
/// generation: adding a share, then turning the link on, their answers
/// delivered in the other order, leaves the replica without the link
/// (check 14). With no fault.
#[test]
fn the_replica_takes_an_older_answer_of_the_same_generation() {
    let f = shortest(replica(
        Rules {
            break_replica_by_generation: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 14);
    assert_eq!(
        f.schedule,
        vec![
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit
            },
            Action::LinkOn { c: C },
            Action::Deliver { i: 2 },
        ]
    );
}

/// The replica is written only from the answer to a change; nothing sends
/// it again. An answer lost to a crash between the shell object's commit
/// and the replica's write leaves the replica behind until the next
/// change, for ever if there is none (check 14).
#[test]
fn the_replica_misses_a_lost_answer() {
    let rules = Rules {
        break_replica_not_resent: true,
        ..Rules::default()
    };
    let f = shortest(replica(rules, DEPTH));
    assert_eq!(f.violation.invariant, 14);
    assert_eq!(
        f.schedule,
        vec![
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit
            },
            Action::Drop { i: 1 }
        ]
    );
}

/// An earlier wording of rule 10 closed a socket whose renewal is refused,
/// even when the refusal answers an ask made at an older generation and the
/// holder has been let back in since (check 18). As written, the app object
/// asks again at its current generation instead.
#[test]
fn a_late_refusal_closes_a_re_admitted_person_s_socket() {
    let f = shortest(sockets_renewed(
        Rules {
            break_late_refusal_closes: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 18, "{f}");
    assert_eq!(
        f.schedule,
        vec![
            Action::Unshare { c: C, p: BO },
            Action::Unshare { c: C, p: ANN },
            Action::Deliver { i: 0 },
            Action::Deliver { i: 5 },
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit
            },
        ]
    );
    assert!(
        sockets_renewed(Rules::default(), DEPTH)
            .run()
            .found
            .is_none(),
        "rule 10 as written still breaks"
    );
}

/// As built, a socket is judged by the time only when its object's alarm
/// rings: an alarm that rings late lets a socket carry a message after its
/// session expired (check 10). As written, each message is judged by the
/// time too.
#[test]
fn a_late_alarm_lets_a_socket_outlive_its_session() {
    let f = shortest(expiry(
        Rules {
            break_socket_time_only_at_alarm: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 10, "{f}");
    eprintln!("{f}");
}

/// As built, a framed page's room script whose one reconnect after 4401
/// `reproof` is refused ends the room for good. When the background
/// hand-off that would have given the browser a newer pass was lost, the
/// page keeps no socket once faults stop, though its holder is admitted
/// (check 22). As written, the room script connects once more after its
/// shell's next hand-off lands.
#[test]
fn a_framed_page_s_room_ends_after_one_refused_reconnect() {
    let f = shortest(room(
        Rules {
            break_room_ends_after_one_reconnect: true,
            ..Rules::default()
        },
        DEPTH,
    ));
    assert_eq!(f.violation.invariant, 22, "{f}");
    eprintln!("{f}");
}
