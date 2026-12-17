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

pub fn world(rules: Rules) -> World {
    World::new(
        rules,
        1,
        2,
        &[ANN, ANN, BO],
        &[Some(0), Some(1), Some(2), None],
    )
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

/// Everything at once, for random walks: two people, three sessions, an
/// anonymous browser, every action.
pub fn everything(rules: Rules) -> (World, Vec<Action>) {
    let w = world(rules);
    let mut a = vec![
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
    }
    (w, a)
}
