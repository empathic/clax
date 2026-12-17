//! A pure, deterministic model of the access protocol in
//! `docs/superpowers/specs/2026-12-17-clax-access-passes-design.md`: the
//! instance, each clax's shell object and app object, and browsers, with an
//! injected clock and a network that may drop, delay, duplicate and reorder
//! every message, crashes that lose memory and keep storage, and the erasure
//! of an app object's storage.
//!
//! The Worker routes and verifies signatures; it holds no state, so the
//! model folds it into the objects it routes to: a pass or ticket exists
//! only if the shell object or the instance made it, and a browser can
//! present any pass it was ever handed.
//!
//! [`World::apply`] takes one [`Action`] and returns the first
//! [`Violation`] of the spec's five invariants that it shows;
//! [`World::heal`] stops the faults and checks invariant 5. [`search`]
//! drives both, breadth first over short schedules and by seeded random
//! walks over long ones.
//!
//! [`Rules`] holds the design as written (`Rules::default()`), one switch
//! per rule that the tests break on purpose to show the checks catch it,
//! and one switch per rule change proposed for a hole the search found.

use std::collections::{BTreeMap, BTreeSet};

pub mod search;

/// Minutes on the injected clock.
pub type Time = u32;
/// A ticket's life.
pub const TICKET_LIFE: Time = 5;
/// Re-proof: the age of `proved` past which a renewal needs a ticket.
pub const REPROOF: Time = 60;
/// Hard limit: the age of `proved` past which no pass is served.
pub const HARD: Time = 24 * 60;

/// A level of access to a clax.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Level {
    View,
    Edit,
}

/// A person's rights on the instance, as rule 8 changes them: the highest
/// level any share can give them, or `None` once removed.
pub type Rights = Option<Level>;

/// A ticket, signed by the instance for one live session.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Ticket {
    pub sid: u8,
    pub pid: u8,
    pub issued: Time,
    /// The person's revision and rights, only under
    /// [`Rules::fix_person_rights_travel`].
    pub person: Option<(u32, Rights)>,
}

/// A pass, signed by a shell object for its own clax.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Pass {
    pub cid: u8,
    pub pid: u8,
    pub sid: u8,
    pub level: Level,
    pub generation: u32,
    pub proved: Time,
    /// Model only, for the checks: when it was issued, and the shell's
    /// change counter then, so "issued before a change" does not lean on
    /// the generation the rules under test maintain.
    pub issued: Time,
    pub seq: u32,
}

/// Where a message goes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum To {
    Instance,
    Shell(u8),
    App(u8),
    Browser(u8),
}

/// A message on the network.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Msg {
    TicketReq {
        b: u8,
    },
    TicketResp {
        b: u8,
        ticket: Ticket,
    },
    PassReq {
        b: u8,
        c: u8,
        ticket: Option<Ticket>,
        old: Option<Pass>,
    },
    PassResp {
        b: u8,
        pass: Pass,
    },
    /// Rule 6: the shell asks the instance to record a first pass.
    Record {
        c: u8,
        b: u8,
        ticket: Ticket,
    },
    Recorded {
        c: u8,
        b: u8,
        ticket: Ticket,
        ok: bool,
        person: Option<(u32, Rights)>,
    },
    /// Rule 3: a generation and the open-to-the-world fact it set.
    Gen {
        c: u8,
        generation: u32,
        open: bool,
    },
    GenAck {
        c: u8,
        generation: u32,
    },
    /// Only under [`Rules::fix_app_pulls_generation`]: an app object with
    /// no generation asks for it, and the shell answers with its own. The
    /// nonce stands for a random number the app object keeps in memory.
    GenPull {
        c: u8,
        nonce: u32,
    },
    GenReply {
        c: u8,
        generation: u32,
        open: bool,
        nonce: u32,
    },
    /// Rule 7.
    Ended {
        c: u8,
        sid: u8,
        pid: u8,
        nid: u32,
    },
    /// Rule 8.
    Person {
        c: u8,
        pid: u8,
        rev: u32,
        rights: Rights,
        nid: u32,
    },
    NoticeAck {
        nid: u32,
    },
    /// The summary each shell sends for the gallery (Decisions).
    Summary {
        c: u8,
        ver: u32,
        persons: Vec<u8>,
    },
    SummaryAck {
        c: u8,
        ver: u32,
    },
    /// Only under [`Rules::break_app_asks_instance`].
    LiveCheck {
        sid: u8,
    },
}

impl Msg {
    pub fn to(&self) -> To {
        match *self {
            Msg::TicketReq { .. } | Msg::Record { .. } | Msg::NoticeAck { .. } => To::Instance,
            Msg::Summary { .. } | Msg::LiveCheck { .. } => To::Instance,
            Msg::TicketResp { b, .. } | Msg::PassResp { b, .. } => To::Browser(b),
            Msg::PassReq { c, .. } | Msg::Recorded { c, .. } | Msg::GenAck { c, .. } => {
                To::Shell(c)
            }
            Msg::GenPull { c, .. } | Msg::Ended { c, .. } | Msg::Person { c, .. } => To::Shell(c),
            Msg::SummaryAck { c, .. } => To::Shell(c),
            Msg::Gen { c, .. } | Msg::GenReply { c, .. } => To::App(c),
        }
    }
}

/// The design as written, with switches that break one rule or apply one
/// proposed fix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rules {
    /// Breaks rule 3: the app object takes any generation, not only a larger one.
    pub break_app_takes_any_generation: bool,
    /// Breaks rule 2: the app object serves a pass past the hard limit.
    pub break_app_ignores_hard_limit: bool,
    /// Breaks rule 5: a renewal without a ticket ignores the re-proof limit.
    pub break_renew_ignores_reproof: bool,
    /// Breaks rule 8: a shell takes a person's revision even if not larger.
    pub break_shell_ignores_revision: bool,
    /// Breaks invariant 4's design: the app object asks the instance
    /// whether a pass's session is live.
    pub break_app_asks_instance: bool,
    /// Breaks rule 7: a shell remembers an ended session by its person.
    pub break_ended_by_person: bool,
    /// Breaks rule 3: opening the site does not raise the generation.
    pub break_open_without_raise: bool,
    /// Breaks rule 10: the app object leaves sockets open on a larger generation.
    pub break_sockets_stay_open: bool,

    /// Fix: a shell raises its generation for a session-ended notice only
    /// the first time it learns that session ended.
    pub fix_notice_once: bool,
    /// Fix: an app object with no generation in storage serves nothing,
    /// ignores generations pushed to it, and asks its shell object for the
    /// current one, taking only the answer to its own question.
    pub fix_app_pulls_generation: bool,
    /// Fix: a ticket and the rule-6 reply carry the person's revision and
    /// rights, and rule 8's notices go to every clax recorded under rule 6
    /// for any of the person's sessions as well as those the gallery names.
    pub fix_person_rights_travel: bool,
    /// Fix: a shell hands out a first pass only while its ticket is alive.
    pub fix_first_pass_ticket_fresh: bool,
}

/// A breach of one of the spec's invariants (1 to 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    pub invariant: u8,
    pub what: String,
}

fn v(invariant: u8, what: impl Into<String>) -> Violation {
    Violation {
        invariant,
        what: what.into(),
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Session {
    pub pid: u8,
    pub ended_at: Option<Time>,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Person {
    pub rev: u32,
    pub rights: Rights,
}

/// The instance. All of it is storage.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Instance {
    pub sessions: Vec<Session>,
    pub persons: Vec<Person>,
    /// Rule 6: (session, clax) that have a pass.
    pub recorded: BTreeSet<(u8, u8)>,
    /// Rule 9: notices kept until taken.
    pub owed: BTreeMap<u32, Msg>,
    pub next_nid: u32,
    /// The gallery: for each clax, the newest summary taken.
    pub gallery: Vec<(u32, Vec<u8>)>,
}

/// A clax's shell object.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Shell {
    // Storage.
    pub shares: BTreeMap<u8, Level>,
    pub open: bool,
    pub generation: u32,
    /// The largest generation its app object has said it keeps.
    pub confirmed: u32,
    pub ended: BTreeSet<u8>,
    pub ended_persons: BTreeSet<u8>,
    /// Rule 8: each person's revision and rights, as notices told it.
    pub persons: BTreeMap<u8, (u32, Rights)>,
    /// Sessions whose first pass here the instance recorded.
    pub recorded: BTreeSet<u8>,
    /// Counts the record's changes; a pass carries it as `seq`.
    pub seq: u32,
    pub last_open_seq: u32,
    pub summary_ver: u32,
    pub summary_acked: u32,
    // Memory.
    pub pending_first: BTreeSet<(u8, Ticket)>,
    /// Changes awaiting their answer: (generation, seq, closes the site).
    pub pending_answers: BTreeSet<(u32, u32, bool)>,
}

/// A clax's app object.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct App {
    // Storage. `None` once erased.
    pub generation: Option<u32>,
    pub open: bool,
    // Memory.
    pub sockets: BTreeSet<(u8, Pass)>,
    /// The nonce of its question for the generation, if it asked one.
    pub awaiting: Option<u32>,
}

/// A browser: a session cookie (or none) and what it was handed.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Browser {
    pub sid: Option<u8>,
    pub ticket: Option<Ticket>,
    /// Passes kept, oldest issued first: at most the oldest and the two
    /// newest, so a browser presents the newest it holds, or its oldest.
    pub passes: Vec<Pass>,
}

/// What the checks observed, kept across crashes.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Log {
    /// Per clax: the largest `seq` of a change that took access away and
    /// was answered as confirmed.
    pub confirmed_access_seq: Vec<u32>,
    /// Per clax: the largest `seq` of a close answered as confirmed.
    pub confirmed_close_seq: Vec<u32>,
    /// Per clax: raises made for notices, and notices that told the shell
    /// something new (invariant 3).
    pub notice_raises: Vec<u32>,
    pub notice_news: Vec<u32>,
    /// Per (clax, person): the largest revision delivered.
    pub max_rev: BTreeMap<(u8, u8), u32>,
}

/// One step of a schedule.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Action {
    Share {
        c: u8,
        p: u8,
        level: Level,
    },
    Unshare {
        c: u8,
        p: u8,
    },
    Open {
        c: u8,
    },
    Close {
        c: u8,
    },
    SignOut {
        s: u8,
    },
    LowerPerson {
        p: u8,
    },
    /// Raises a person's rights on the instance; rule 8 owes no notice.
    RaisePerson {
        p: u8,
    },
    GetTicket {
        b: u8,
    },
    AskPass {
        b: u8,
        c: u8,
        ticket: bool,
        old: bool,
    },
    Request {
        b: u8,
        c: u8,
        pick: Pick,
        write: bool,
    },
    OpenSocket {
        b: u8,
        c: u8,
    },
    SocketSend {
        b: u8,
        c: u8,
    },
    Deliver {
        i: u8,
    },
    Duplicate {
        i: u8,
    },
    Drop {
        i: u8,
    },
    /// The receiver handles the message, keeps what it wrote, and crashes
    /// before sending anything.
    DeliverThenCrash {
        i: u8,
    },
    Crash {
        to: To,
    },
    WipeApp {
        c: u8,
    },
    InstanceAlarm,
    ShellAlarm {
        c: u8,
    },
    AppAlarm {
        c: u8,
    },
    Advance {
        minutes: Time,
    },
}

/// Which pass a browser presents.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Pick {
    None,
    Oldest,
    Latest,
}

/// The whole system.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct World {
    pub rules: Rules,
    pub now: Time,
    pub instance: Instance,
    pub shells: Vec<Shell>,
    pub apps: Vec<App>,
    pub browsers: Vec<Browser>,
    /// In flight, sorted: the order is not delivery order.
    pub net: Vec<Msg>,
    pub log: Log,
    /// Model only: the next fresh nonce.
    pub next_nonce: u32,
}

impl World {
    /// `sessions[s]` is session `s`'s person; `browsers[b]` its session,
    /// `None` for a browser with no cookie.
    pub fn new(
        rules: Rules,
        claxen: u8,
        persons: u8,
        sessions: &[u8],
        browsers: &[Option<u8>],
    ) -> Self {
        let n = claxen as usize;
        World {
            rules,
            now: 0,
            instance: Instance {
                sessions: sessions
                    .iter()
                    .map(|&pid| Session {
                        pid,
                        ended_at: None,
                    })
                    .collect(),
                persons: (0..persons)
                    .map(|_| Person {
                        rev: 0,
                        rights: Some(Level::Edit),
                    })
                    .collect(),
                recorded: BTreeSet::new(),
                owed: BTreeMap::new(),
                next_nid: 0,
                gallery: vec![(0, Vec::new()); n],
            },
            shells: (0..n)
                .map(|_| Shell {
                    shares: BTreeMap::new(),
                    open: false,
                    generation: 0,
                    confirmed: 0,
                    ended: BTreeSet::new(),
                    ended_persons: BTreeSet::new(),
                    persons: BTreeMap::new(),
                    recorded: BTreeSet::new(),
                    seq: 0,
                    last_open_seq: 0,
                    summary_ver: 0,
                    summary_acked: 0,
                    pending_first: BTreeSet::new(),
                    pending_answers: BTreeSet::new(),
                })
                .collect(),
            apps: (0..n)
                .map(|_| App {
                    generation: Some(0),
                    open: false,
                    sockets: BTreeSet::new(),
                    awaiting: None,
                })
                .collect(),
            browsers: browsers
                .iter()
                .map(|&sid| Browser {
                    sid,
                    ticket: None,
                    passes: Vec::new(),
                })
                .collect(),
            net: Vec::new(),
            log: Log {
                confirmed_access_seq: vec![0; n],
                confirmed_close_seq: vec![0; n],
                notice_raises: vec![0; n],
                notice_news: vec![0; n],
                max_rev: BTreeMap::new(),
            },
            next_nonce: 0,
        }
    }

    fn flush(&mut self, out: Vec<Msg>) {
        self.net.extend(out);
        self.net.sort();
    }

    fn in_flight(&self, m: &Msg) -> bool {
        self.net.contains(m)
    }

    fn session_ended(&self, sid: u8) -> Option<Time> {
        self.instance.sessions[sid as usize].ended_at
    }

    /// What the shell's record admits `pid` to, by what the shell knows.
    fn admits(&self, c: u8, pid: u8) -> Option<Level> {
        let sh = &self.shells[c as usize];
        let share = *sh.shares.get(&pid)?;
        let rights = sh
            .persons
            .get(&pid)
            .map(|x| x.1)
            .unwrap_or(Some(Level::Edit))?;
        Some(share.min(rights))
    }

    /// The truth invariant 5 judges by: the record, the person's rights on
    /// the instance, and whether the session is live.
    pub fn truly_admitted(&self, c: u8, sid: u8) -> Option<Level> {
        let s = &self.instance.sessions[sid as usize];
        if s.ended_at.is_some() {
            return None;
        }
        let rights = self.instance.persons[s.pid as usize].rights?;
        let share = *self.shells[c as usize].shares.get(&s.pid)?;
        Some(share.min(rights))
    }

    /// Applies one action; `Err` is the first invariant it breaks.
    pub fn apply(&mut self, a: &Action) -> Result<(), Violation> {
        let mut out = Vec::new();
        let r = self.step(a, &mut out);
        self.flush(out);
        r
    }

    fn step(&mut self, a: &Action, out: &mut Vec<Msg>) -> Result<(), Violation> {
        match *a {
            Action::Share { c, p, level } => self.share(c, p, Some(level), out),
            Action::Unshare { c, p } => self.share(c, p, None, out),
            Action::Open { c } => {
                let sh = &mut self.shells[c as usize];
                if !sh.open {
                    sh.open = true;
                    sh.seq += 1;
                    sh.last_open_seq = sh.seq;
                    if !self.rules.break_open_without_raise {
                        sh.generation += 1;
                    }
                    let m = Msg::Gen {
                        c,
                        generation: sh.generation,
                        open: true,
                    };
                    out.push(m);
                }
                Ok(())
            }
            Action::Close { c } => {
                let sh = &mut self.shells[c as usize];
                if sh.open {
                    sh.open = false;
                    sh.seq += 1;
                    sh.generation += 1;
                    sh.pending_answers.insert((sh.generation, sh.seq, true));
                    let m = Msg::Gen {
                        c,
                        generation: sh.generation,
                        open: false,
                    };
                    out.push(m);
                }
                Ok(())
            }
            Action::SignOut { s } => {
                if self.instance.sessions[s as usize].ended_at.is_none() {
                    self.instance.sessions[s as usize].ended_at = Some(self.now);
                    let pid = self.instance.sessions[s as usize].pid;
                    let claxen: Vec<u8> = self
                        .instance
                        .recorded
                        .iter()
                        .filter(|(sid, _)| *sid == s)
                        .map(|(_, c)| *c)
                        .collect();
                    for c in claxen {
                        let nid = self.instance.next_nid;
                        self.instance.next_nid += 1;
                        let m = Msg::Ended {
                            c,
                            sid: s,
                            pid,
                            nid,
                        };
                        self.instance.owed.insert(nid, m.clone());
                        out.push(m);
                    }
                }
                Ok(())
            }
            Action::LowerPerson { p } => {
                let person = &mut self.instance.persons[p as usize];
                let lower = match person.rights {
                    Some(Level::Edit) => Some(Level::View),
                    _ => None,
                };
                if person.rights.is_none() {
                    return Ok(());
                }
                person.rights = lower;
                person.rev += 1;
                let rev = person.rev;
                let mut targets: BTreeSet<u8> = self
                    .instance
                    .gallery
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| g.1.contains(&p))
                    .map(|(c, _)| c as u8)
                    .collect();
                if self.rules.fix_person_rights_travel {
                    for (sid, c) in &self.instance.recorded {
                        if self.instance.sessions[*sid as usize].pid == p {
                            targets.insert(*c);
                        }
                    }
                }
                for c in targets {
                    let nid = self.instance.next_nid;
                    self.instance.next_nid += 1;
                    let m = Msg::Person {
                        c,
                        pid: p,
                        rev,
                        rights: lower,
                        nid,
                    };
                    self.instance.owed.insert(nid, m.clone());
                    out.push(m);
                }
                Ok(())
            }
            Action::RaisePerson { p } => {
                let person = &mut self.instance.persons[p as usize];
                let higher = match person.rights {
                    None => Some(Level::View),
                    _ => Some(Level::Edit),
                };
                if person.rights != higher {
                    person.rights = higher;
                    person.rev += 1;
                }
                Ok(())
            }
            Action::GetTicket { b } => {
                if self.browsers[b as usize].sid.is_some() {
                    out.push(Msg::TicketReq { b });
                }
                Ok(())
            }
            Action::AskPass { b, c, ticket, old } => {
                let br = &self.browsers[b as usize];
                let ticket = if ticket { br.ticket } else { None };
                let old = if old {
                    br.passes.iter().rev().find(|p| p.cid == c).copied()
                } else {
                    None
                };
                if ticket.is_some() || old.is_some() {
                    out.push(Msg::PassReq { b, c, ticket, old });
                }
                Ok(())
            }
            Action::Request { b, c, pick, write } => {
                let pass = self.pick(b, c, pick);
                if pick != Pick::None && pass.is_none() {
                    return Ok(());
                }
                self.serve(c, b, pass, write, out).map(|_| ())
            }
            Action::OpenSocket { b, c } => {
                let Some(pass) = self.pick(b, c, Pick::Latest) else {
                    return Ok(());
                };
                if self.serve(c, b, Some(pass), false, out)? {
                    self.apps[c as usize].sockets.insert((b, pass));
                }
                Ok(())
            }
            Action::SocketSend { b, c } => {
                let socks: Vec<Pass> = self.apps[c as usize]
                    .sockets
                    .iter()
                    .filter(|(sb, _)| *sb == b)
                    .map(|(_, p)| *p)
                    .collect();
                for p in socks {
                    self.check_served(c, Some(&p))?;
                }
                Ok(())
            }
            Action::Deliver { i } => {
                let Some(m) = self.net.get(i as usize).cloned() else {
                    return Ok(());
                };
                self.net.remove(i as usize);
                self.handle(m, out)
            }
            Action::Duplicate { i } => {
                let Some(m) = self.net.get(i as usize).cloned() else {
                    return Ok(());
                };
                self.handle(m, out)
            }
            Action::Drop { i } => {
                if (i as usize) < self.net.len() {
                    self.net.remove(i as usize);
                }
                Ok(())
            }
            Action::DeliverThenCrash { i } => {
                let Some(m) = self.net.get(i as usize).cloned() else {
                    return Ok(());
                };
                self.net.remove(i as usize);
                let to = m.to();
                let mut lost = Vec::new();
                let r = self.handle(m, &mut lost);
                self.crash(to);
                r
            }
            Action::Crash { to } => {
                self.crash(to);
                Ok(())
            }
            Action::WipeApp { c } => {
                let app = &mut self.apps[c as usize];
                app.generation = None;
                app.open = false;
                app.sockets.clear();
                app.awaiting = None;
                if self.rules.fix_app_pulls_generation {
                    self.pull(c, out);
                }
                Ok(())
            }
            Action::InstanceAlarm => {
                let owed: Vec<Msg> = self
                    .instance
                    .owed
                    .values()
                    .filter(|m| !self.in_flight(m))
                    .cloned()
                    .collect();
                out.extend(owed);
                Ok(())
            }
            Action::ShellAlarm { c } => {
                let sh = &self.shells[c as usize];
                let mut ms = Vec::new();
                if sh.confirmed < sh.generation {
                    ms.push(Msg::Gen {
                        c,
                        generation: sh.generation,
                        open: sh.open,
                    });
                }
                if sh.summary_acked < sh.summary_ver {
                    ms.push(Msg::Summary {
                        c,
                        ver: sh.summary_ver,
                        persons: sh.shares.keys().copied().collect(),
                    });
                }
                ms.retain(|m| !self.in_flight(m));
                out.extend(ms);
                Ok(())
            }
            Action::AppAlarm { c } => {
                if self.rules.fix_app_pulls_generation && self.apps[c as usize].generation.is_none()
                {
                    self.pull(c, out);
                }
                Ok(())
            }
            Action::Advance { minutes } => {
                self.now += minutes;
                if !self.rules.break_app_ignores_hard_limit {
                    let now = self.now;
                    for app in &mut self.apps {
                        app.sockets.retain(|(_, p)| now - p.proved <= HARD);
                    }
                }
                Ok(())
            }
        }
    }

    /// A request from browser `b` to clax `c`'s site with the pass it
    /// picks: whether the app object served it.
    pub fn request(&mut self, b: u8, c: u8, pick: Pick, write: bool) -> Result<bool, Violation> {
        let pass = self.pick(b, c, pick);
        if pick != Pick::None && pass.is_none() {
            return Ok(false);
        }
        let mut out = Vec::new();
        let r = self.serve(c, b, pass, write, &mut out);
        self.flush(out);
        r
    }

    /// An app object with no generation asks its shell for it, once per
    /// nonce, again only if the question is no longer in flight.
    fn pull(&mut self, c: u8, out: &mut Vec<Msg>) {
        let nonce = match self.apps[c as usize].awaiting {
            Some(n) => n,
            None => {
                let n = self.next_nonce;
                self.next_nonce += 1;
                self.apps[c as usize].awaiting = Some(n);
                n
            }
        };
        let m = Msg::GenPull { c, nonce };
        if !self.in_flight(&m) && !out.contains(&m) {
            out.push(m);
        }
    }

    fn pick(&self, b: u8, c: u8, pick: Pick) -> Option<Pass> {
        let mut it = self.browsers[b as usize]
            .passes
            .iter()
            .filter(|p| p.cid == c);
        match pick {
            Pick::None => None,
            Pick::Oldest => it.next().copied(),
            Pick::Latest => it.next_back().copied(),
        }
    }

    fn crash(&mut self, to: To) {
        match to {
            To::Instance | To::Browser(_) => {}
            To::Shell(c) => {
                let sh = &mut self.shells[c as usize];
                sh.pending_first.clear();
                sh.pending_answers.clear();
            }
            To::App(c) => {
                self.apps[c as usize].sockets.clear();
                self.apps[c as usize].awaiting = None;
            }
        }
    }

    /// An owner's change to a share: `None` removes it.
    fn share(
        &mut self,
        c: u8,
        p: u8,
        level: Option<Level>,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let sh = &mut self.shells[c as usize];
        let prev = sh.shares.get(&p).copied();
        if prev == level {
            return Ok(());
        }
        match level {
            Some(l) => {
                sh.shares.insert(p, l);
            }
            None => {
                sh.shares.remove(&p);
            }
        }
        sh.seq += 1;
        sh.summary_ver += 1;
        let takes_away = match (prev, level) {
            (Some(_), None) => true,
            (Some(a), Some(b)) => b < a,
            _ => false,
        };
        let summary = Msg::Summary {
            c,
            ver: sh.summary_ver,
            persons: sh.shares.keys().copied().collect(),
        };
        let mut gen_msg = None;
        if takes_away {
            sh.generation += 1;
            sh.pending_answers.insert((sh.generation, sh.seq, false));
            gen_msg = Some(Msg::Gen {
                c,
                generation: sh.generation,
                open: sh.open,
            });
        }
        out.push(summary);
        if let Some(m) = gen_msg {
            out.push(m);
        }
        Ok(())
    }

    /// The app object's decision on one request (rule 2).
    fn serve(
        &mut self,
        c: u8,
        _b: u8,
        pass: Option<Pass>,
        write: bool,
        out: &mut Vec<Msg>,
    ) -> Result<bool, Violation> {
        if self.rules.break_app_asks_instance
            && let Some(p) = &pass
        {
            out.push(Msg::LiveCheck { sid: p.sid });
        }
        let app = &self.apps[c as usize];
        let current = if self.rules.fix_app_pulls_generation {
            app.generation
        } else {
            Some(app.generation.unwrap_or(0))
        };
        let Some(current) = current else {
            self.pull(c, out);
            return Ok(false);
        };
        let served = match &pass {
            Some(p) => {
                p.cid == c
                    && p.generation >= current
                    && (self.rules.break_app_ignores_hard_limit || self.now - p.proved <= HARD)
                    && (!write || p.level == Level::Edit)
            }
            None => app.open && !write,
        };
        if served {
            self.check_served(c, pass.as_ref())?;
        }
        Ok(served)
    }

    /// Invariants 1 and 2 on a request the app object served.
    fn check_served(&self, c: u8, pass: Option<&Pass>) -> Result<(), Violation> {
        match pass {
            Some(p) => {
                let confirmed = self.log.confirmed_access_seq[c as usize];
                if p.seq < confirmed {
                    return Err(v(
                        1,
                        format!(
                            "served a pass issued at change {} after change {} took access away and was answered as confirmed",
                            p.seq, confirmed
                        ),
                    ));
                }
                if self.session_ended(p.sid).is_some() && self.now - p.proved > HARD {
                    return Err(v(
                        2,
                        format!(
                            "served a pass of ended session {} proved at {} at {}, past the hard limit",
                            p.sid, p.proved, self.now
                        ),
                    ));
                }
            }
            None => {
                let closed = self.log.confirmed_close_seq[c as usize];
                if closed > self.shells[c as usize].last_open_seq {
                    return Err(v(
                        1,
                        "served a request with no pass after closing the site was answered as confirmed",
                    ));
                }
            }
        }
        Ok(())
    }

    fn handle(&mut self, m: Msg, out: &mut Vec<Msg>) -> Result<(), Violation> {
        match m {
            Msg::TicketReq { b } => {
                let Some(sid) = self.browsers[b as usize].sid else {
                    return Ok(());
                };
                let s = &self.instance.sessions[sid as usize];
                let person = &self.instance.persons[s.pid as usize];
                if s.ended_at.is_none() && person.rights.is_some() {
                    let ticket = Ticket {
                        sid,
                        pid: s.pid,
                        issued: self.now,
                        person: self
                            .rules
                            .fix_person_rights_travel
                            .then_some((person.rev, person.rights)),
                    };
                    out.push(Msg::TicketResp { b, ticket });
                }
                Ok(())
            }
            Msg::TicketResp { b, ticket } => {
                self.browsers[b as usize].ticket = Some(ticket);
                Ok(())
            }
            Msg::PassReq { b, c, ticket, old } => self.shell_pass(c, b, ticket, old, out),
            Msg::PassResp { b, pass } => {
                let ps = &mut self.browsers[b as usize].passes;
                if !ps.contains(&pass) {
                    ps.push(pass);
                    ps.sort_by_key(|p| (p.issued, p.seq, p.generation, p.level));
                    if ps.len() > 3 {
                        ps.remove(1);
                    }
                }
                Ok(())
            }
            Msg::Record { c, b, ticket } => {
                let s = &self.instance.sessions[ticket.sid as usize];
                let person = &self.instance.persons[s.pid as usize];
                let ok = s.ended_at.is_none() && person.rights.is_some();
                let info = self
                    .rules
                    .fix_person_rights_travel
                    .then_some((person.rev, person.rights));
                if ok {
                    self.instance.recorded.insert((ticket.sid, c));
                }
                out.push(Msg::Recorded {
                    c,
                    b,
                    ticket,
                    ok,
                    person: info,
                });
                Ok(())
            }
            Msg::Recorded {
                c,
                b,
                ticket,
                ok,
                person,
            } => {
                let sh = &mut self.shells[c as usize];
                if !sh.pending_first.remove(&(b, ticket)) || !ok {
                    return Ok(());
                }
                sh.recorded.insert(ticket.sid);
                if let Some((rev, rights)) = person {
                    self.take_person(c, ticket.pid, rev, rights, out)?;
                }
                if self.rules.fix_first_pass_ticket_fresh && self.now - ticket.issued > TICKET_LIFE
                {
                    return Ok(());
                }
                if self.ended_here(c, ticket.sid, ticket.pid) {
                    return Ok(());
                }
                let Some(level) = self.admits(c, ticket.pid) else {
                    return Ok(());
                };
                self.issue(c, b, ticket.sid, ticket.pid, level, ticket.issued, out)
            }
            Msg::Gen {
                c,
                generation,
                open,
            }
            | Msg::GenReply {
                c,
                generation,
                open,
                ..
            } => {
                let rules = self.rules;
                let app = &mut self.apps[c as usize];
                let take = match (app.generation, &m) {
                    (None, Msg::GenReply { nonce, .. }) => app.awaiting == Some(*nonce),
                    (None, _) => !rules.fix_app_pulls_generation && generation > 0,
                    (Some(g), _) => generation > g || rules.break_app_takes_any_generation,
                };
                if take {
                    app.awaiting = None;
                }
                if take {
                    app.generation = Some(generation);
                    app.open = open;
                    if !rules.break_sockets_stay_open {
                        app.sockets.retain(|(_, p)| p.generation >= generation);
                    }
                }
                if let Some(g) = app.generation {
                    out.push(Msg::GenAck { c, generation: g });
                }
                Ok(())
            }
            Msg::GenAck { c, generation } => {
                let sh = &mut self.shells[c as usize];
                sh.confirmed = sh.confirmed.max(generation);
                let done: Vec<(u32, u32, bool)> = sh
                    .pending_answers
                    .iter()
                    .filter(|(g, _, _)| *g <= generation)
                    .copied()
                    .collect();
                for a in done {
                    sh.pending_answers.remove(&a);
                    let (_, seq, close) = a;
                    let slot = if close {
                        &mut self.log.confirmed_close_seq[c as usize]
                    } else {
                        &mut self.log.confirmed_access_seq[c as usize]
                    };
                    *slot = (*slot).max(seq);
                }
                Ok(())
            }
            Msg::GenPull { c, nonce } => {
                let sh = &self.shells[c as usize];
                out.push(Msg::GenReply {
                    c,
                    generation: sh.generation,
                    open: sh.open,
                    nonce,
                });
                Ok(())
            }
            Msg::Ended { c, sid, pid, nid } => {
                let rules = self.rules;
                let sh = &mut self.shells[c as usize];
                let news = sh.ended.insert(sid);
                if rules.break_ended_by_person {
                    sh.ended_persons.insert(pid);
                }
                if news || !rules.fix_notice_once {
                    sh.generation += 1;
                    self.log.notice_raises[c as usize] += 1;
                    out.push(Msg::Gen {
                        c,
                        generation: sh.generation,
                        open: sh.open,
                    });
                }
                if news {
                    self.log.notice_news[c as usize] += 1;
                }
                out.push(Msg::NoticeAck { nid });
                self.check_notices(c)
            }
            Msg::Person {
                c,
                pid,
                rev,
                rights,
                nid,
            } => {
                self.take_person(c, pid, rev, rights, out)?;
                out.push(Msg::NoticeAck { nid });
                self.check_notices(c)
            }
            Msg::NoticeAck { nid } => {
                self.instance.owed.remove(&nid);
                Ok(())
            }
            Msg::Summary { c, ver, persons } => {
                let g = &mut self.instance.gallery[c as usize];
                if ver > g.0 {
                    *g = (ver, persons);
                }
                out.push(Msg::SummaryAck { c, ver });
                Ok(())
            }
            Msg::SummaryAck { c, ver } => {
                let sh = &mut self.shells[c as usize];
                sh.summary_acked = sh.summary_acked.max(ver);
                Ok(())
            }
            Msg::LiveCheck { sid } => Err(v(
                4,
                format!("a site request made the instance check session {sid}"),
            )),
        }
    }

    /// Rule 8 at a shell: a revision no larger than the one held is ignored.
    fn take_person(
        &mut self,
        c: u8,
        pid: u8,
        rev: u32,
        rights: Rights,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let rules = self.rules;
        let slot = self.log.max_rev.entry((c, pid)).or_insert(0);
        *slot = (*slot).max(rev);
        let sh = &mut self.shells[c as usize];
        let (held, prev) = sh
            .persons
            .get(&pid)
            .copied()
            .unwrap_or((0, Some(Level::Edit)));
        if rev > held || rules.break_shell_ignores_revision {
            sh.persons.insert(pid, (rev, rights));
            if rights < prev {
                sh.generation += 1;
                self.log.notice_raises[c as usize] += 1;
                self.log.notice_news[c as usize] += 1;
                out.push(Msg::Gen {
                    c,
                    generation: sh.generation,
                    open: sh.open,
                });
            }
        }
        self.check_notices(c)
    }

    /// Invariant 3 at a shell after it took a notice, or a person's
    /// revision from a ticket.
    fn check_notices(&self, c: u8) -> Result<(), Violation> {
        let raises = self.log.notice_raises[c as usize];
        let news = self.log.notice_news[c as usize];
        if raises != news {
            return Err(v(
                3,
                format!(
                    "clax {c} raised its generation {raises} times for notices that told it {news} new things"
                ),
            ));
        }
        for ((cc, pid), max) in &self.log.max_rev {
            if *cc != c {
                continue;
            }
            let held = self.shells[c as usize]
                .persons
                .get(pid)
                .map(|x| x.0)
                .unwrap_or(0);
            if held != *max {
                return Err(v(
                    3,
                    format!(
                        "clax {c} holds revision {held} of person {pid} after revision {max} was delivered"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn ended_here(&self, c: u8, sid: u8, pid: u8) -> bool {
        let sh = &self.shells[c as usize];
        sh.ended.contains(&sid)
            || (self.rules.break_ended_by_person && sh.ended_persons.contains(&pid))
    }

    /// Rule 5 and rule 6 at a shell.
    fn shell_pass(
        &mut self,
        c: u8,
        b: u8,
        ticket: Option<Ticket>,
        old: Option<Pass>,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let now = self.now;
        let ticket = ticket.filter(|t| now - t.issued <= TICKET_LIFE);
        if old.is_some_and(|o| o.cid != c) {
            return Ok(());
        }
        let (sid, pid) = match (&ticket, &old) {
            (Some(t), Some(o)) if (t.sid, t.pid) != (o.sid, o.pid) => return Ok(()),
            (Some(t), _) => (t.sid, t.pid),
            (None, Some(o)) => (o.sid, o.pid),
            (None, None) => return Ok(()),
        };
        if let Some(Ticket {
            person: Some((rev, rights)),
            ..
        }) = ticket
        {
            self.take_person(c, pid, rev, rights, out)?;
        }
        if self.ended_here(c, sid, pid) {
            return Ok(());
        }
        let Some(level) = self.admits(c, pid) else {
            return Ok(());
        };
        let proved = match (&ticket, &old) {
            (Some(t), _) => t.issued,
            (None, Some(o)) => {
                if now - o.proved > REPROOF && !self.rules.break_renew_ignores_reproof {
                    return Ok(());
                }
                o.proved
            }
            (None, None) => unreachable!(),
        };
        if !self.shells[c as usize].recorded.contains(&sid) {
            let Some(t) = ticket else { return Ok(()) };
            self.shells[c as usize].pending_first.insert((b, t));
            out.push(Msg::Record { c, b, ticket: t });
            return Ok(());
        }
        self.issue(c, b, sid, pid, level, proved, out)
    }

    #[allow(clippy::too_many_arguments)]
    fn issue(
        &mut self,
        c: u8,
        b: u8,
        sid: u8,
        pid: u8,
        level: Level,
        proved: Time,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        if self.session_ended(sid).is_some() && self.now - proved > REPROOF {
            return Err(v(
                2,
                format!(
                    "issued a pass to ended session {sid} at {} with proved {proved}, past the re-proof limit",
                    self.now
                ),
            ));
        }
        let sh = &self.shells[c as usize];
        let pass = Pass {
            cid: c,
            pid,
            sid,
            level,
            generation: sh.generation,
            proved,
            issued: self.now,
            seq: sh.seq,
        };
        out.push(Msg::PassResp { b, pass });
        Ok(())
    }

    /// Delivers everything in flight, oldest kind first, and fires every
    /// alarm, until nothing moves: the faults have stopped.
    pub fn settle(&mut self) -> Result<(), Violation> {
        for _ in 0..400 {
            if self.net.is_empty() {
                let before = self.net.len();
                self.apply(&Action::InstanceAlarm)?;
                for c in 0..self.shells.len() as u8 {
                    self.apply(&Action::ShellAlarm { c })?;
                    self.apply(&Action::AppAlarm { c })?;
                }
                if self.net.len() == before {
                    return Ok(());
                }
            }
            self.apply(&Action::Deliver { i: 0 })?;
        }
        Err(v(5, "messages never stopped after the faults did"))
    }

    /// Invariant 5: stops the faults, then every browser reloads (a ticket,
    /// a pass) and is served exactly as the record admits it; every pass a
    /// browser the record does not admit holds is refused; a request with
    /// no pass is served exactly while the site is open; every change is
    /// confirmed.
    pub fn heal(&mut self) -> Result<(), Violation> {
        self.settle()?;
        for c in 0..self.shells.len() as u8 {
            let sh = &self.shells[c as usize];
            if sh.confirmed < sh.generation {
                return Err(v(
                    5,
                    format!(
                        "clax {c}'s generation {} is never confirmed (its app object said {})",
                        sh.generation, sh.confirmed
                    ),
                ));
            }
        }
        for b in 0..self.browsers.len() as u8 {
            for c in 0..self.shells.len() as u8 {
                let Some(sid) = self.browsers[b as usize].sid else {
                    let mut out = Vec::new();
                    let served = self.serve(c, b, None, false, &mut out)?;
                    self.flush(out);
                    let open = self.shells[c as usize].open;
                    if served != open {
                        return Err(v(
                            5,
                            format!(
                                "a request with no pass to clax {c} is {} while the record says the site is {}",
                                if served { "served" } else { "refused" },
                                if open { "open" } else { "closed" }
                            ),
                        ));
                    }
                    continue;
                };
                self.apply(&Action::GetTicket { b })?;
                self.settle()?;
                self.apply(&Action::AskPass {
                    b,
                    c,
                    ticket: true,
                    old: false,
                })?;
                self.settle()?;
                let truth = self.truly_admitted(c, sid);
                match truth {
                    Some(level) => {
                        let mut out = Vec::new();
                        let latest = self.pick(b, c, Pick::Latest);
                        let read = latest.is_some() && self.serve(c, b, latest, false, &mut out)?;
                        let write = latest.is_some() && self.serve(c, b, latest, true, &mut out)?;
                        self.flush(out);
                        if !read || write != (level == Level::Edit) {
                            return Err(v(
                                5,
                                format!(
                                    "browser {b} (session {sid}), which the record admits to clax {c} at {level:?}, is served read={read} write={write}"
                                ),
                            ));
                        }
                    }
                    None => {
                        let held: Vec<Pass> = self.browsers[b as usize]
                            .passes
                            .iter()
                            .filter(|p| p.cid == c)
                            .copied()
                            .collect();
                        for p in held {
                            let mut out = Vec::new();
                            let served = self.serve(c, b, Some(p), false, &mut out)?;
                            self.flush(out);
                            if served {
                                return Err(v(
                                    5,
                                    format!(
                                        "browser {b} (session {sid}), which the record does not admit to clax {c}, is served with {p:?}"
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
