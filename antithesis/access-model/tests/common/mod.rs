//! The scenarios the tests search: a start state built without faults, and
//! the actions a schedule may take besides the network's.
#![allow(dead_code)]

use access_model::search::{self, Budget, Outcome};
use access_model::{Action, Level, Pick, Rules, To, World};

/// Clax 0.
pub const C: u8 = 0;
/// Persons: Ann (0) has sessions 0 and 1; Bo (1) has session 2.
pub const ANN: u8 = 0;
pub const BO: u8 = 1;
/// Browsers: 0 and 1 are Ann's two sessions, 2 is Bo's, 3 has no cookie.
pub const ANN_0: u8 = 0;
pub const ANN_1: u8 = 1;
pub const BO_2: u8 = 2;
pub const NOBODY: u8 = 3;
/// Person 2 made clax 0 and has no session.
pub const MAKER: u8 = 2;

/// The spec's first draft: a sign-out raised the generation on every take
/// of its notice, and none of the rules the search later showed are needed.
pub fn first_draft() -> Rules {
    Rules {
        break_sign_out_raises_generation: true,
        break_sign_out_raises_each_time: true,
        break_app_reads_lost_generation_as_zero: true,
        break_person_rights_by_gallery_only: true,
        break_first_pass_after_ticket_expires: true,
        ..Rules::default()
    }
}

/// Ann's browser 0 is a page framed by the shell; the others are tabs of
/// their own.
pub fn world(rules: Rules) -> World {
    let mut w = World::new(
        rules,
        1,
        3,
        &[ANN, ANN, BO],
        &[Some(0), Some(1), Some(2), None],
    );
    w.browsers[ANN_0 as usize].framed = true;
    w.instance.makers[C as usize] = MAKER;
    w
}

pub fn ok(w: &mut World, a: Action) {
    w.apply(&a)
        .unwrap_or_else(|e| panic!("setup step {a:?}: {e:?}"));
}

pub fn settle(w: &mut World) {
    w.settle().unwrap_or_else(|e| panic!("setup settle: {e:?}"));
}

/// The browser loads the page: a ticket, then a pass, with no fault.
pub fn load(w: &mut World, b: u8) {
    ok(w, Action::GetTicket { b });
    settle(w);
    ok(
        w,
        Action::AskPass {
            b,
            c: C,
            ticket: true,
            old: true,
        },
    );
    settle(w);
}

/// A named search: its start, its alphabet and its bounds.
pub struct Scenario {
    pub name: &'static str,
    pub start: World,
    pub alphabet: Vec<Action>,
    pub budget: Budget,
    pub depth: usize,
}

impl Scenario {
    pub fn run(&self) -> Outcome {
        let o = search::bfs(
            &self.start,
            &self.alphabet,
            self.budget,
            self.depth,
            3_000_000,
            true,
        );
        eprintln!(
            "{}: depth {} budget {:?}: {} states, {} schedules' steps, complete {}{}",
            self.name,
            self.depth,
            self.budget,
            o.states,
            o.transitions,
            o.complete,
            o.found
                .as_ref()
                .map(|f| format!("\n{f}"))
                .unwrap_or_default()
        );
        o
    }
}

fn faults() -> Budget {
    Budget {
        drops: 1,
        dups: 1,
        crashes: 1,
        wipes: 0,
    }
}

/// Ann's share removed, lowered and re-added while her browser renews,
/// reads, writes and holds a socket.
pub fn share_removed(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    Scenario {
        name: "share removed and re-added",
        start: w,
        alphabet: vec![
            Action::Unshare { c: C, p: ANN },
            Action::Share {
                c: C,
                p: ANN,
                level: Level::Edit,
            },
            Action::Share {
                c: C,
                p: ANN,
                level: Level::View,
            },
            Action::AskPass {
                b: ANN_0,
                c: C,
                ticket: false,
                old: true,
            },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Oldest,
                write: false,
            },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Latest,
                write: true,
            },
            Action::OpenSocket { b: ANN_0, c: C },
            Action::SocketSend { b: ANN_0, c: C },
            Action::ShellAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// The site opened and closed to the world, with a browser that has no
/// cookie asking for it.
pub fn open_close(rules: Rules, depth: usize) -> Scenario {
    Scenario {
        name: "site opened and closed to the world",
        start: world(rules),
        alphabet: vec![
            Action::Open { c: C },
            Action::Close { c: C },
            Action::Request {
                b: NOBODY,
                c: C,
                pick: Pick::None,
                write: false,
            },
            Action::ShellAlarm { c: C },
            Action::AppAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// One of Ann's two sessions signs out while both renew, with and without
/// tickets, and hold sockets, as time reaches and passes the re-proof and
/// hard limits.
pub fn sign_out(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    load(&mut w, ANN_1);
    Scenario {
        name: "one of two sessions signs out",
        start: w,
        alphabet: vec![
            Action::SignOut { s: 0 },
            Action::GetTicket { b: ANN_0 },
            Action::AskPass {
                b: ANN_0,
                c: C,
                ticket: true,
                old: true,
            },
            Action::AskPass {
                b: ANN_0,
                c: C,
                ticket: false,
                old: true,
            },
            Action::AskPass {
                b: ANN_1,
                c: C,
                ticket: false,
                old: true,
            },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::OpenSocket { b: ANN_0, c: C },
            Action::SocketSend { b: ANN_0, c: C },
            Action::OpenSocket { b: ANN_1, c: C },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
            Action::Advance { minutes: 61 },
            Action::Advance {
                minutes: access_model::HARD,
            },
        ],
        budget: faults(),
        depth,
    }
}

/// The scenario with Ann's second session holding no pass, so that check 6
/// has nothing to see and a breach of another check comes first.
pub fn alone(mut s: Scenario) -> Scenario {
    s.start.browsers[ANN_1 as usize].passes.clear();
    s
}

pub const HARD_STEP: u32 = access_model::HARD + 1;

/// A first pass races its session's sign-out.
pub fn first_pass_race(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    ok(&mut w, Action::GetTicket { b: ANN_0 });
    settle(&mut w);
    Scenario {
        name: "a first pass races a sign-out",
        start: w,
        alphabet: vec![
            Action::AskPass {
                b: ANN_0,
                c: C,
                ticket: true,
                old: false,
            },
            Action::SignOut { s: 0 },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
            Action::Advance { minutes: 6 },
            Action::Advance { minutes: 61 },
        ],
        budget: faults(),
        depth,
    }
}

/// A person's rights on the instance lowered (rule 8) around a share to them.
pub fn person_lowered(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    Scenario {
        name: "a person's rights lowered around a share",
        start: w,
        alphabet: vec![
            Action::LowerPerson { p: ANN },
            Action::LowerPerson { p: BO },
            Action::RaisePerson { p: ANN },
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit,
            },
            Action::GetTicket { b: BO_2 },
            Action::AskPass {
                b: BO_2,
                c: C,
                ticket: true,
                old: true,
            },
            Action::Request {
                b: BO_2,
                c: C,
                pick: Pick::Latest,
                write: true,
            },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Latest,
                write: true,
            },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// The app object's storage is erased.
pub fn app_erased(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    Scenario {
        name: "the app object's storage is erased",
        start: w,
        alphabet: vec![
            Action::Unshare { c: C, p: ANN },
            Action::Open { c: C },
            Action::WipeApp { c: C },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Oldest,
                write: false,
            },
            Action::Request {
                b: NOBODY,
                c: C,
                pick: Pick::None,
                write: false,
            },
            Action::ShellAlarm { c: C },
            Action::AppAlarm { c: C },
        ],
        budget: Budget {
            drops: 1,
            dups: 0,
            crashes: 1,
            wipes: 1,
        },
        depth,
    }
}

/// One of Ann's two sessions signs out around the erasure of the app
/// object's storage: the app object must learn the ended session again
/// from the answer to its question (rule 7's last sentence).
pub fn erased_after_sign_out(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    load(&mut w, ANN_1);
    Scenario {
        name: "a sign-out around an erased app object",
        start: w,
        alphabet: vec![
            Action::SignOut { s: 0 },
            Action::WipeApp { c: C },
            Action::Request {
                b: ANN_0,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::OpenSocket { b: ANN_1, c: C },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
            Action::AppAlarm { c: C },
        ],
        budget: Budget {
            drops: 1,
            dups: 1,
            crashes: 1,
            wipes: 1,
        },
        depth,
    }
}

/// Ann's session 1, a tab of its own, near its expiry (minute 30):
/// extended, signed out and renewed, with a socket, as the expiry passes.
pub fn expiry(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    w.instance.sessions[1].expires = 30;
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    load(&mut w, ANN_0);
    load(&mut w, ANN_1);
    Scenario {
        name: "a session extended, signed out and expiring",
        start: w,
        alphabet: vec![
            Action::Extend { s: 1 },
            Action::SignOut { s: 1 },
            Action::GetTicket { b: ANN_1 },
            Action::AskPass {
                b: ANN_1,
                c: C,
                ticket: true,
                old: true,
            },
            Action::AskPass {
                b: ANN_1,
                c: C,
                ticket: false,
                old: true,
            },
            Action::Load { b: ANN_1, c: C },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::OpenSocket { b: ANN_1, c: C },
            Action::SocketSend { b: ANN_1, c: C },
            Action::SocketRenew {
                b: ANN_1,
                from: ANN_1,
                pick: Pick::Latest,
            },
            Action::Advance { minutes: 10 },
            Action::Advance { minutes: 30 },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// The clax's link turned off and on again around a link visitor (the
/// browser with no cookie), with a socket, an erased app object and the
/// re-proof limit.
pub fn link(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(&mut w, Action::LinkOn { c: C });
    ok(&mut w, Action::AskLinkPass { b: NOBODY, c: C });
    settle(&mut w);
    Scenario {
        name: "the link turned off and on again",
        start: w,
        alphabet: vec![
            Action::LinkOff { c: C },
            Action::LinkOn { c: C },
            Action::AskLinkPass { b: NOBODY, c: C },
            Action::Load { b: NOBODY, c: C },
            Action::Request {
                b: NOBODY,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::OpenSocket { b: NOBODY, c: C },
            Action::SocketSend { b: NOBODY, c: C },
            Action::SocketRenew {
                b: NOBODY,
                from: NOBODY,
                pick: Pick::Latest,
            },
            Action::WipeApp { c: C },
            Action::ShellAlarm { c: C },
            Action::AppAlarm { c: C },
            Action::Advance { minutes: 61 },
        ],
        budget: Budget {
            drops: 1,
            dups: 1,
            crashes: 1,
            wipes: 1,
        },
        depth,
    }
}

/// Rule 12: passes presented on Ann's open socket: her own newer and
/// older, her other session's, a link visitor's, around a sign-out.
pub fn socket_passes(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    ok(&mut w, Action::LinkOn { c: C });
    settle(&mut w);
    load(&mut w, ANN_0);
    load(&mut w, ANN_1);
    ok(&mut w, Action::AskLinkPass { b: NOBODY, c: C });
    settle(&mut w);
    let mut alphabet = vec![
        Action::OpenSocket { b: ANN_0, c: C },
        Action::Advance { minutes: 10 },
        Action::AskPass {
            b: ANN_0,
            c: C,
            ticket: false,
            old: true,
        },
        Action::SignOut { s: 0 },
        Action::SocketSend { b: ANN_0, c: C },
        Action::InstanceAlarm,
        Action::ShellAlarm { c: C },
    ];
    for from in [ANN_0, ANN_1, NOBODY] {
        for pick in [Pick::Oldest, Pick::Latest] {
            alphabet.push(Action::SocketRenew {
                b: ANN_0,
                from,
                pick,
            });
        }
    }
    Scenario {
        name: "passes presented on an open socket",
        start: w,
        alphabet,
        budget: faults(),
        depth,
    }
}

/// Rule 11: Ann (a framed page and a tab of its own) and Bo (a tab of
/// its own), each loaded, while their shares change and the site opens
/// and closes; their requests renew their passes in place.
pub fn renewal(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    for p in [ANN, BO] {
        ok(
            &mut w,
            Action::Share {
                c: C,
                p,
                level: Level::Edit,
            },
        );
    }
    settle(&mut w);
    load(&mut w, ANN_0);
    load(&mut w, ANN_1);
    load(&mut w, BO_2);
    let mut alphabet = vec![
        Action::Unshare { c: C, p: BO },
        Action::Unshare { c: C, p: ANN },
        Action::Share {
            c: C,
            p: BO,
            level: Level::Edit,
        },
        Action::Open { c: C },
        Action::Close { c: C },
        Action::Load { b: ANN_1, c: C },
        Action::ShellAlarm { c: C },
        Action::AppAlarm { c: C },
    ];
    for b in [ANN_1, BO_2] {
        alphabet.push(Action::Request {
            b,
            c: C,
            pick: Pick::Latest,
            write: false,
        });
    }
    Scenario {
        name: "passes renewed in place as shares change",
        start: w,
        alphabet,
        budget: Budget {
            drops: 1,
            dups: 1,
            crashes: 1,
            wipes: 1,
        },
        depth,
    }
}

/// Rule 10: Ann's tab of its own and Bo each hold an open socket while
/// their shares change and the site opens; the app object hibernates.
pub fn sockets_renewed(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    for p in [ANN, BO] {
        ok(
            &mut w,
            Action::Share {
                c: C,
                p,
                level: Level::Edit,
            },
        );
    }
    settle(&mut w);
    for b in [ANN_1, BO_2] {
        load(&mut w, b);
        ok(&mut w, Action::OpenSocket { b, c: C });
    }
    Scenario {
        name: "sockets renewed in place",
        start: w,
        alphabet: vec![
            Action::Unshare { c: C, p: BO },
            Action::Unshare { c: C, p: ANN },
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit,
            },
            Action::Open { c: C },
            Action::SocketSend { b: ANN_1, c: C },
            Action::SocketSend { b: BO_2, c: C },
            Action::Hibernate { c: C },
            Action::AppAlarm { c: C },
            Action::ShellAlarm { c: C },
            Action::Advance { minutes: 61 },
        ],
        budget: faults(),
        depth,
    }
}

/// Rule 13: clax 0's maker removed and reinstated (revisions in any
/// order), racing a share to Bo, with the site open to the world.
pub fn maker(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    w.instance.persons[MAKER as usize].rights = Some(Level::View);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    ok(&mut w, Action::Open { c: C });
    settle(&mut w);
    load(&mut w, ANN_1);
    Scenario {
        name: "a maker taken down and reinstated",
        start: w,
        alphabet: vec![
            Action::LowerPerson { p: MAKER },
            Action::RaisePerson { p: MAKER },
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit,
            },
            Action::Unshare { c: C, p: ANN },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::Request {
                b: NOBODY,
                c: C,
                pick: Pick::None,
                write: false,
            },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// The replica section: changes that raise a generation and changes that
/// do not, their answers lost, repeated and reordered.
pub fn replica(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    w.replica = true;
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::Edit,
        },
    );
    settle(&mut w);
    Scenario {
        name: "the instance's replica",
        start: w,
        alphabet: vec![
            Action::Share {
                c: C,
                p: BO,
                level: Level::Edit,
            },
            Action::Unshare { c: C, p: BO },
            Action::Unshare { c: C, p: ANN },
            Action::LinkOn { c: C },
            Action::LinkOff { c: C },
            Action::Open { c: C },
            Action::ShellAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// Everything at once, for random walks: two people, three sessions, an
/// anonymous browser, every action.
pub fn everything(rules: Rules) -> (World, Vec<Action>) {
    let mut w = world(rules);
    w.instance.sessions[1].expires = 90;
    w.replica = true;
    w.leaks = true;
    let mut a = vec![
        Action::Extend { s: 1 },
        Action::LinkOn { c: C },
        Action::LinkOff { c: C },
        Action::AskLinkPass { b: NOBODY, c: C },
        Action::LowerPerson { p: MAKER },
        Action::RaisePerson { p: MAKER },
        Action::Open { c: C },
        Action::Close { c: C },
        Action::SignOut { s: 0 },
        Action::SignOut { s: 2 },
        Action::LowerPerson { p: ANN },
        Action::LowerPerson { p: BO },
        Action::RaisePerson { p: ANN },
        Action::RaisePerson { p: BO },
        Action::WipeApp { c: C },
        Action::InstanceAlarm,
        Action::ShellAlarm { c: C },
        Action::AppAlarm { c: C },
        Action::Advance { minutes: 1 },
        Action::Advance { minutes: 6 },
        Action::Advance { minutes: 61 },
        Action::Advance {
            minutes: access_model::HARD,
        },
        Action::Advance { minutes: HARD_STEP },
        Action::Crash { to: To::Shell(C) },
        Action::Crash { to: To::App(C) },
        Action::Hibernate { c: C },
        Action::Background {
            b: ANN_0,
            c: C,
            lost: false,
        },
        Action::Background {
            b: ANN_0,
            c: C,
            lost: true,
        },
        Action::LoseCookie { b: ANN_0, c: C },
        Action::Advance { minutes: 50 },
    ];
    for p in [ANN, BO] {
        a.push(Action::Unshare { c: C, p });
        a.push(Action::Share {
            c: C,
            p,
            level: Level::Edit,
        });
        a.push(Action::Share {
            c: C,
            p,
            level: Level::View,
        });
    }
    for b in [ANN_0, ANN_1, BO_2, NOBODY] {
        a.push(Action::GetTicket { b });
        for (ticket, old) in [(true, false), (true, true), (false, true)] {
            a.push(Action::AskPass {
                b,
                c: C,
                ticket,
                old,
            });
        }
        for pick in [Pick::None, Pick::Oldest, Pick::Latest] {
            for write in [false, true] {
                a.push(Action::Request {
                    b,
                    c: C,
                    pick,
                    write,
                });
            }
        }
        a.push(Action::OpenSocket { b, c: C });
        a.push(Action::SocketSend { b, c: C });
        a.push(Action::Load { b, c: C });
        a.push(Action::Reconnect { b, c: C });
        a.push(Action::RedeemLeaked { b, c: C });
        for from in [ANN_0, ANN_1, BO_2, NOBODY] {
            for pick in [Pick::Oldest, Pick::Latest] {
                a.push(Action::SocketRenew { b, from, pick });
            }
        }
    }
    (w, a)
}

/// Rule 2's visitor and rule 11's raised level: the site open to the
/// world, Ann's share removed, re-added at View and raised to Edit, and
/// her second session signed out, while that tab reads, writes and holds
/// a socket, and the site closes.
pub fn visitor(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    ok(
        &mut w,
        Action::Share {
            c: C,
            p: ANN,
            level: Level::View,
        },
    );
    ok(&mut w, Action::Open { c: C });
    settle(&mut w);
    load(&mut w, ANN_1);
    ok(&mut w, Action::OpenSocket { b: ANN_1, c: C });
    Scenario {
        name: "a refused pass on an open site, and a raised level",
        start: w,
        alphabet: vec![
            Action::Unshare { c: C, p: ANN },
            Action::Share {
                c: C,
                p: ANN,
                level: Level::Edit,
            },
            Action::SignOut { s: 1 },
            Action::Close { c: C },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: false,
            },
            Action::Request {
                b: ANN_1,
                c: C,
                pick: Pick::Latest,
                write: true,
            },
            Action::OpenSocket { b: ANN_1, c: C },
            Action::SocketSend { b: ANN_1, c: C },
            Action::InstanceAlarm,
            Action::ShellAlarm { c: C },
            Action::AppAlarm { c: C },
        ],
        budget: faults(),
        depth,
    }
}

/// The hand-off: Ann's framed page and her tab of its own get passes by
/// codes, whose addresses (with the state's SHA-256 beside each) everyone
/// reads at once; Bo and the browser with no cookie present every code
/// they read with their own state cookies. Codes outlive their minute,
/// states their ten, handshakes overlap past half a state's life.
pub fn handoff(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    w.leaks = true;
    for p in [ANN, BO] {
        ok(
            &mut w,
            Action::Share {
                c: C,
                p,
                level: Level::Edit,
            },
        );
    }
    ok(&mut w, Action::LinkOn { c: C });
    settle(&mut w);
    load(&mut w, BO_2);
    ok(&mut w, Action::GetTicket { b: ANN_0 });
    ok(&mut w, Action::GetTicket { b: ANN_1 });
    settle(&mut w);
    Scenario {
        name: "the hand-off, its codes read by everyone",
        start: w,
        alphabet: vec![
            Action::AskPass {
                b: ANN_0,
                c: C,
                ticket: true,
                old: false,
            },
            Action::AskPass {
                b: ANN_1,
                c: C,
                ticket: true,
                old: false,
            },
            Action::AskLinkPass { b: NOBODY, c: C },
            Action::RedeemLeaked { b: BO_2, c: C },
            Action::RedeemLeaked { b: NOBODY, c: C },
            Action::RedeemLeaked { b: ANN_1, c: C },
            Action::SignOut { s: 0 },
            Action::Unshare { c: C, p: ANN },
            Action::Advance { minutes: 1 },
            Action::Advance { minutes: 5 },
        ],
        budget: faults(),
        depth,
    }
}

/// Rule 10's held sockets and rule 11's background re-proof: Ann's framed
/// page holds a socket whose pass nears the re-proof limit while Bo's
/// share is removed; her shell re-proves every 50 minutes and when she
/// loses her cookie; held sockets give up, 4401 `reproof` closes are
/// connected again.
pub fn room(rules: Rules, depth: usize) -> Scenario {
    let mut w = world(rules);
    for p in [ANN, BO] {
        ok(
            &mut w,
            Action::Share {
                c: C,
                p,
                level: Level::Edit,
            },
        );
    }
    settle(&mut w);
    load(&mut w, ANN_0);
    ok(&mut w, Action::OpenSocket { b: ANN_0, c: C });
    ok(&mut w, Action::Advance { minutes: 50 });
    Scenario {
        name: "held sockets, 4401 and the background re-proof",
        start: w,
        alphabet: vec![
            Action::Unshare { c: C, p: BO },
            Action::Background {
                b: ANN_0,
                c: C,
                lost: false,
            },
            Action::Background {
                b: ANN_0,
                c: C,
                lost: true,
            },
            Action::LoseCookie { b: ANN_0, c: C },
            Action::Reconnect { b: ANN_0, c: C },
            Action::SocketSend { b: ANN_0, c: C },
            Action::AppAlarm { c: C },
            Action::ShellAlarm { c: C },
            Action::Advance { minutes: 1 },
            Action::Advance { minutes: 11 },
        ],
        budget: faults(),
        depth,
    }
}
