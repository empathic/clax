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
//! present any pass it was ever handed. A browser is handed a pass by the
//! hand-off: a code its shell object holds the pass under, bound to the
//! state secret in the browser's cookie at the site, which the browser
//! redeems as soon as the code reaches it (a site request, so one step);
//! [`World::leaks`] lets every browser read every code's address. A site
//! that renews a pass in place sets it on its answer.
//!
//! [`World::apply`] takes one [`Action`] and returns the first
//! [`Violation`] of the spec's five invariants, or of checks 6 and 7, that
//! it shows; [`World::heal`] stops the faults and checks invariant 5.
//! [`search`] drives both, breadth first over short schedules and by seeded
//! random walks over long ones.
//!
//! [`Rules`] holds the design as written (`Rules::default()`), one switch
//! per rule that the tests break on purpose to show the checks catch it,
//! and one switch per rule the search showed is needed, which undoes it.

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
/// How long a new session lives before it expires, unless extended.
pub const SESSION_LIFE: Time = 30 * 24 * 60;
/// How much [`Action::Extend`] lengthens a session.
pub const EXTENSION: Time = 120;
/// A hand-off code's life (60 seconds).
pub const CODE_LIFE: Time = 1;
/// A hand-off state secret's life.
pub const STATE_LIFE: Time = 10;
/// A framed page's background hand-off.
pub const BACKGROUND: Time = 50;
/// The least time between two hand-offs a framed page starts for a lost
/// cookie.
pub const REPORT_GAP: Time = 10;
/// Give-up limit: a socket held this long closes 1013 (60 seconds).
pub const GIVE_UP: Time = 1;
/// The person and session a link pass names: none.
pub const LINK: u8 = u8::MAX;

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
    /// When the session expires.
    pub expires: Time,
    /// The person's revision and rights; `None` under
    /// [`Rules::break_person_rights_by_gallery_only`].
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
    /// When its session expires; never, for a link pass.
    pub expires: Time,
    /// A link pass: no person, no session (both [`LINK`]), no expiry;
    /// `proved` is when the shell last found the link on.
    pub link: bool,
    /// Model only, for the checks: when it was issued, and the shell's
    /// change counter then, so "issued before a change" does not lean on
    /// the generation the rules under test maintain.
    pub issued: Time,
    pub seq: u32,
    /// Model only: the browser whose hand-off it was issued for (check 19).
    pub to: u8,
}

/// A clax's access as the instance's replica holds it: the record, the
/// generation and the version of the answer it was written from.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct Row {
    pub generation: u32,
    pub version: u32,
    pub shares: Vec<(u8, Level)>,
    pub link: bool,
    pub open: bool,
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
    /// A pass asked for browser `b`, with the SHA-256 of its state at
    /// clax `c`'s site (the hand-off): the shell holds the pass under a
    /// code bound to it.
    PassReq {
        b: u8,
        c: u8,
        ticket: Option<Ticket>,
        old: Option<Pass>,
        state: u32,
    },
    /// A renewed pass set as the site's cookie on the response to the
    /// request that waited for it (rule 11).
    PassResp {
        b: u8,
        pass: Pass,
    },
    /// The hand-off: the code a shell holds a pass under, and the state it
    /// is bound to, as the address browser `b` is sent to carries them. The
    /// browser follows it at once: it redeems the code at the site.
    Code {
        b: u8,
        c: u8,
        /// The code; the model names it by the pass it holds, which the
        /// browser cannot read.
        code: Pass,
        state: u32,
    },
    /// Rule 6: the shell asks the instance to record a first pass.
    Record {
        c: u8,
        b: u8,
        ticket: Ticket,
        state: u32,
    },
    Recorded {
        c: u8,
        b: u8,
        ticket: Ticket,
        state: u32,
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
    /// Rule 3: an app object with no generation asks for it, and the shell
    /// answers with its own and, by rule 7, the sessions that ended within
    /// the hard limit. The nonce stands for a random number the app object
    /// keeps in memory.
    GenPull {
        c: u8,
        nonce: u32,
    },
    GenReply {
        c: u8,
        generation: u32,
        open: bool,
        nonce: u32,
        ended: Vec<(u8, Time)>,
    },
    /// Rule 7: the instance tells a shell a session ended.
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
    /// Rule 7: a shell tells its app object a session ended; `at` is when
    /// the shell learned it, no earlier than the session's end. Sent again
    /// from the shell's alarm until acknowledged.
    AppEnded {
        c: u8,
        sid: u8,
        at: Time,
    },
    AppEndedAck {
        c: u8,
        sid: u8,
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
    /// Rule 11: an app object asks its shell to renew a pass refused only
    /// for a smaller generation, for browser `b`'s request.
    AppRenew {
        c: u8,
        b: u8,
        pass: Pass,
        generation: u32,
        write: bool,
    },
    AppRenewed {
        c: u8,
        b: u8,
        old: Pass,
        new: Option<Pass>,
        write: bool,
        /// The app object's generation when it asked.
        asked_at: u32,
    },
    /// Rule 13.
    Maker {
        c: u8,
        pid: u8,
        rev: u32,
        down: bool,
        nid: u32,
    },
    /// The replica section: a shell's answer to a change, from which the
    /// instance writes its rows.
    Answer {
        c: u8,
        row: Row,
    },
    /// Not under [`Rules::break_replica_not_resent`].
    AnswerAck {
        c: u8,
        version: u32,
    },
    /// A link visitor asks for a link pass.
    LinkPassReq {
        b: u8,
        c: u8,
        state: u32,
    },
}

impl Msg {
    pub fn to(&self) -> To {
        match *self {
            Msg::TicketReq { .. } | Msg::Record { .. } | Msg::NoticeAck { .. } => To::Instance,
            Msg::Summary { .. } | Msg::LiveCheck { .. } => To::Instance,
            Msg::TicketResp { b, .. } | Msg::PassResp { b, .. } | Msg::Code { b, .. } => {
                To::Browser(b)
            }
            Msg::LinkPassReq { c, .. } | Msg::AppRenew { c, .. } => To::Shell(c),
            Msg::Maker { c, .. } | Msg::AnswerAck { c, .. } => To::Shell(c),
            Msg::Answer { .. } => To::Instance,
            Msg::AppRenewed { c, .. } => To::App(c),
            Msg::PassReq { c, .. } | Msg::Recorded { c, .. } | Msg::GenAck { c, .. } => {
                To::Shell(c)
            }
            Msg::GenPull { c, .. } | Msg::Ended { c, .. } | Msg::Person { c, .. } => To::Shell(c),
            Msg::SummaryAck { c, .. } | Msg::AppEndedAck { c, .. } => To::Shell(c),
            Msg::Gen { c, .. } | Msg::GenReply { c, .. } | Msg::AppEnded { c, .. } => To::App(c),
        }
    }
}

/// The design as written (`Rules::default()`), with switches that break
/// one rule, or undo one rule the search showed is needed.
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
    /// Breaks rule 10: a socket waiting for its pass's renewal in place
    /// still carries messages.
    pub break_sockets_stay_open: bool,

    /// Undoes rule 7 as written: a shell that takes a session-ended notice
    /// raises its clax's generation, as the first draft had it, instead of
    /// telling its app object the session's ID.
    pub break_sign_out_raises_generation: bool,
    /// With [`Rules::break_sign_out_raises_generation`]: the shell raises it
    /// on every take of the notice, not only the first.
    pub break_sign_out_raises_each_time: bool,
    /// Undoes rule 3's last sentence: an app object with no generation in
    /// storage reads it as 0 and takes generations pushed to it.
    pub break_app_reads_lost_generation_as_zero: bool,
    /// Undoes rule 8's second half: a ticket and rule 6's answer carry no
    /// revision and rights, and the notices go only where the gallery says.
    pub break_person_rights_by_gallery_only: bool,
    /// Undoes rule 6's last sentence: a shell hands out a first pass
    /// whenever the instance's answer arrives, its ticket alive or not.
    pub break_first_pass_after_ticket_expires: bool,
    /// Breaks rule 7: the app object forgets an ended session when the hard
    /// limit is reached, not once it has passed.
    pub break_app_forgets_at_hard_limit: bool,
    /// Breaks rule 7's last sentence: the answer to an app object's question
    /// for the generation leaves out the ended sessions.
    pub break_reply_omits_ended: bool,
    /// Rule 7 read without retries: a shell tells its app object a session
    /// ended once, and does not send it again until it is acknowledged.
    pub break_app_told_once: bool,
    /// Rule 7 read with rule 3's "ignores generations sent to it": an app
    /// object with no generation in storage acknowledges a session's end
    /// and does not keep it.
    pub break_erased_app_ignores_ended: bool,
    /// Breaks rule 2: the app object serves a pass after its session's
    /// expiry.
    pub break_app_ignores_expiry: bool,
    /// Breaks rule 10: a socket stays open past its pass's expiry.
    pub break_socket_outlives_expiry: bool,
    /// Breaks the link pass's rule: turning the link off raises no
    /// generation.
    pub break_link_off_without_raise: bool,
    /// Breaks rule 12: the app object lets any pass it would serve carry an
    /// open socket, of any session, older or not, and checks nothing else.
    pub break_socket_takes_any_pass: bool,
    /// Breaks rule 11: the app object does not renew in place; a pass
    /// refused for a smaller generation is refused.
    pub break_no_renewal_in_place: bool,
    /// Breaks rule 11: a page load in a tab of its own past the re-proof
    /// limit is refused, not redirected.
    pub break_load_never_redirects: bool,
    /// Breaks rule 11: the app object serves a renewed pass by the answer
    /// alone, without checking it against its own generation.
    pub break_app_serves_answer_unchecked: bool,
    /// Breaks rule 5 in a renewal in place: the shell renews at the old
    /// pass's level whatever its record says.
    pub break_renew_in_place_ignores_record: bool,
    /// Breaks rule 5 in a renewal in place: the shell renews a session it
    /// knows ended, or whose expiry or re-proof limit has passed.
    pub break_renew_in_place_ignores_session: bool,

    /// A reading of rule 13 the text allows: a shell keeps one revision per
    /// person, for rule 8's notices and rule 13's alike.
    pub break_maker_shares_revision_slot: bool,
    /// Breaks rule 13: taking a maker down raises no generation.
    pub break_takedown_without_raise: bool,

    /// Undoes rule 13's "raises its generation either way": reinstating a
    /// maker raises none, so an open site's open fact never travels again.
    pub break_reinstate_without_raise: bool,
    /// Undoes the replica's record version: the answer with the larger or
    /// equal generation wins.
    pub break_replica_by_generation: bool,
    /// Undoes the replica's resending: the record is sent only with the
    /// answer to a change.
    pub break_replica_not_resent: bool,
    /// Undoes rule 11's "asks again if no answer comes": the app object
    /// asks only once for a given pass and generation.
    pub break_asks_once: bool,
    /// Undoes rule 10's renewal of sockets in place: a larger generation
    /// closes every socket whose pass carries a smaller one.
    pub break_sockets_close_on_generation: bool,
    /// Breaks rule 2: a refused pass served as a visitor's on an open site
    /// is credited to the pass's person and session.
    pub break_visitor_keeps_identity: bool,
    /// Breaks rule 2: a refused pass is refused on an open site too.
    pub break_refused_pass_not_visitor: bool,
    /// Breaks rule 2: closing the site leaves visitors' sockets open.
    pub break_visitor_sockets_outlive_close: bool,
    /// Breaks rule 11: a request needing a higher level than its pass's
    /// is refused, with no renewal in place.
    pub break_no_level_renewal: bool,
    /// Breaks rule 11's "asks again only after a short wait": a refused
    /// renewal is kept, and that pass is never renewed again.
    pub break_app_caches_refusal: bool,
    /// Undoes rule 10's late refusal, as an earlier wording had it: a
    /// refusal of a renewal asked at a smaller generation than the app
    /// object now holds closes the socket, instead of asking again at its
    /// current one.
    pub break_late_refusal_closes: bool,
    /// Breaks rule 10: the app object knows which sockets wait for a
    /// renewal only in memory, so after hibernation it never asks for them.
    pub break_socket_wait_in_memory: bool,

    /// Breaks the hand-off: the site sets a code's pass without checking
    /// the browser's state cookie.
    pub break_site_ignores_state: bool,
    /// Breaks the hand-off: a code is not spent when it is read.
    pub break_code_reusable: bool,
    /// Breaks the hand-off: a code is redeemed after its life.
    pub break_code_outlives_life: bool,
    /// Breaks rule 10: a held socket is never given up.
    pub break_held_never_gives_up: bool,
    /// Rule 10 as built: a socket is judged by the time (its session's
    /// expiry, the hard limit) only when its object's alarm rings, so a
    /// late alarm lets it carry messages past either.
    pub break_socket_time_only_at_alarm: bool,
    /// Rule 10 as built: a framed page's room script whose one reconnect
    /// after 4401 is refused ends the room for good, even once its shell's
    /// next hand-off gives the browser a pass that would be served.
    pub break_room_ends_after_one_reconnect: bool,
}

impl Rules {
    /// Rule 7: whether an app object still keeps a session that ended at
    /// or before `at`, at `now`: until the hard limit has passed.
    pub fn app_keeps_ended(&self, now: Time, at: Time) -> bool {
        if self.break_app_forgets_at_hard_limit {
            now - at < HARD
        } else {
            now - at <= HARD
        }
    }
}

/// A breach of one of the spec's invariants (1 to 5), or of a promise the
/// spec makes outside them:
/// 6. the owner's decision that a sign-out affects only the session that
///    signed out (no other session's pass is refused, no other socket
///    closed);
/// 7. rule 7's: once an app object has taken a session's end it serves no
///    pass of that session again;
/// 8. rule 11's: once faults stop, a person the record admits, with a live
///    session, or a link visitor while the link is on, who loads a page is
///    served, after a re-proof if one is started, and never left refused;
/// 9. rule 12's: an open socket takes a pass only of its own session (or
///    a link pass for a link pass), never an older one, never one of a
///    session the app object knows ended;
/// 10. rule 2's: no pass is served at or after its session's expiry;
/// 11. rule 11's safety: a pass renewed in place is served only if its
///     shell's record admitted its holder at its level when it renewed
///     it, and the session was not known ended, expired or past re-proof;
/// 12. rule 11's aim, once faults stop: a person still admitted, or a link
///     visitor while the link is on, whose pass was proved within the
///     re-proof limit has a request that is not a page load served by that
///     pass, and a write too if admitted at Edit (a level raised since
///     included), with no re-proof;
/// 14. the replica section's: once faults stop, the instance's replica of
///     a clax's access equals its shell object's record;
/// 15. rule 10's: once faults stop, no socket still waits for its pass's
///     renewal (a lost ask, a crash, hibernation or a second change in
///     between cannot leave it waiting for ever);
/// 16. rule 10's aim: a socket is closed at a larger generation or a
///     refused renewal only if its holder is no longer admitted, a change
///     took their access, or its pass is past the re-proof limit or its
///     expiry;
/// 17. rule 2's: once faults stop, while the site is open, a pass of
///     someone the record does not admit is served as an anonymous
///     visitor's, never by the pass;
/// 18. rule 10's: no socket of a holder the record admits is closed on a
///     refusal answering an ask made at a smaller generation than the app
///     object holds.
/// 19. the hand-off's: a code's pass is set only in the browser whose
///     hand-off it was, even when everyone reads every code's address;
/// 20. the hand-off's: a site sets no code's pass that was read before or
///     is past its life;
/// 21. rule 10's give-up: once an app object's alarm rings, no socket is
///     held for the give-up limit or longer;
/// 22. rule 10's and rule 11's aim, once faults stop: a framed page whose
///     holder is admitted and whose socket closed to connect again (1013,
///     4401 `reproof`) has a socket that lives by a pass again after its
///     shell's next background hand-off.
///
/// Rule 2's visitor is credited to no one, so invariants 1 and 7 judge
/// only what is served by a pass.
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
    /// When it expires; [`Action::Extend`] makes it later.
    pub expires: Time,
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
    /// Who made each clax ([`LINK`] for no one the model removes).
    pub makers: Vec<u8>,
    /// The replica section: the instance's rows of each clax's access.
    pub replica: Vec<Row>,
}

/// A clax's shell object.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Shell {
    // Storage.
    pub shares: BTreeMap<u8, Level>,
    pub open: bool,
    /// The clax's link is on.
    pub link: bool,
    /// Rule 13: its maker was removed, as the newest notice told it.
    pub down: bool,
    pub maker_rev: u32,
    /// The replica section: the largest version the instance said it kept
    /// (not under [`Rules::break_replica_not_resent`]).
    pub answered: u32,
    pub generation: u32,
    /// The largest generation its app object has said it keeps.
    pub confirmed: u32,
    /// Rule 7: sessions it was told ended, and when it learned each.
    pub ended: BTreeMap<u8, Time>,
    /// Ended sessions its app object has not acknowledged.
    pub ended_untold: BTreeSet<u8>,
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
    /// The hand-off: passes held under a code (the code's SHA-256 stands
    /// as the code), each with the state it is bound to and when it
    /// expires.
    /// A code is named by its pass, which no two codes share; `true` once
    /// a site read it (kept only under [`Rules::break_code_reusable`]).
    pub codes: BTreeMap<Pass, (u32, Time, bool)>,
    // Memory.
    pub pending_first: BTreeSet<(u8, Ticket, u32)>,
    /// Changes awaiting their answer: (generation, seq, closes the site).
    pub pending_answers: BTreeSet<(u32, u32, bool)>,
}

impl Shell {
    /// Its record as an answer carries it.
    pub fn row(&self) -> Row {
        Row {
            generation: self.generation,
            version: self.seq,
            shares: self.shares.iter().map(|(p, l)| (*p, *l)).collect(),
            link: self.link,
            open: self.open,
        }
    }
}

/// A clax's app object.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct App {
    // Storage. `None` once erased.
    pub generation: Option<u32>,
    pub open: bool,
    /// Rule 7: sessions that ended, kept until the hard limit has passed
    /// since the time each came with.
    pub ended: BTreeMap<u8, Time>,
    // Memory.
    pub sockets: BTreeSet<(u8, Pass)>,
    /// The nonce of its question for the generation, if it asked one.
    pub awaiting: Option<u32>,
    /// Rule 11: the passes, with its generation then, it asked its shell
    /// to renew.
    pub asked: BTreeSet<(Pass, u32)>,
    /// Sockets waiting for a renewal, kept only under
    /// [`Rules::break_socket_wait_in_memory`]; otherwise read from each
    /// socket's pass and the generation in storage.
    pub waiting: BTreeSet<(u8, Pass)>,
    /// Rule 2: browsers with a socket served as an anonymous visitor's.
    pub visitor_sockets: BTreeSet<u8>,
    /// Passes whose renewal was refused, kept only under
    /// [`Rules::break_app_caches_refusal`].
    pub refused: BTreeSet<Pass>,
    /// Rule 10: since when each held socket is held, kept on the socket.
    pub held_at: BTreeMap<(u8, Pass), Time>,
}

/// A browser: a session cookie (or none) and what it was handed.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Browser {
    pub sid: Option<u8>,
    /// Rule 11: a page framed by the shell, whose shell page re-proves in
    /// the background; otherwise a tab of its own.
    pub framed: bool,
    pub ticket: Option<Ticket>,
    /// Passes kept, oldest issued first: at most the oldest and the two
    /// newest, so a browser presents the newest it holds, or its oldest.
    pub passes: Vec<Pass>,
    /// The hand-off: its state secret at each clax's site, and when the
    /// site issued it. Handshakes share it while more than half its life
    /// is left.
    pub state: BTreeMap<u8, (u32, Time)>,
    /// Rule 11, a framed page: when its shell last ran the hand-off in the
    /// background, and when it last did so for a lost cookie.
    pub background_at: Time,
    pub reported_at: Option<Time>,
    /// Rule 11, a framed page: claxen whose background hand-off waits for
    /// the ticket asked for it.
    pub reproving: BTreeSet<u8>,
    /// Rule 10: claxen whose socket closed for the page to connect again,
    /// `true` for 4401 `reproof`, after which the room script connects
    /// once more.
    pub reconnect: BTreeMap<u8, bool>,
    /// Claxen whose room the room script ended.
    pub room_ended: BTreeSet<u8>,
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
    /// something new (invariant 3: never more raises than news).
    pub notice_raises: Vec<u32>,
    pub notice_news: Vec<u32>,
    /// Per (clax, person): the largest revision delivered.
    pub max_rev: BTreeMap<(u8, u8), u32>,
    /// (clax, session): the app object took the session's end (check 7).
    pub app_learned: BTreeSet<(u8, u8)>,
    /// (clax, generation) raised for a sign-out alone, and its session
    /// (check 6).
    pub sign_out_gens: BTreeMap<(u8, u32), u8>,
    /// Passes a shell renewed in place that its record did not admit, or
    /// for a session it knew ended, expired or past re-proof (check 11).
    pub bad_renewals: BTreeSet<Pass>,
    /// (clax, person) whose access a change took away, [`LINK`] for the
    /// link (check 16).
    pub took_from: BTreeSet<(u8, u8)>,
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
    /// The instance extends a live session by [`EXTENSION`].
    Extend {
        s: u8,
    },
    LinkOn {
        c: u8,
    },
    LinkOff {
        c: u8,
    },
    /// A browser asks for a link pass (rule 11's redirect for a link
    /// visitor, or a first visit by the link).
    AskLinkPass {
        b: u8,
        c: u8,
    },
    /// The hand-off: browser `b` presents at clax `c`'s site the newest
    /// code it read that was not handed to it, with the state's SHA-256 the
    /// address carried and its own state cookie.
    RedeemLeaked {
        b: u8,
        c: u8,
    },
    /// Rule 11: a framed page's shell runs the hand-off in a hidden frame,
    /// when its 50 minutes are up, or (`lost`) once the frame reported it
    /// lost its cookie, at most once per [`REPORT_GAP`].
    Background {
        b: u8,
        c: u8,
        lost: bool,
    },
    /// A framed page's browser loses its cookie at clax `c`'s site.
    LoseCookie {
        b: u8,
        c: u8,
    },
    /// Rule 10: a page whose socket closed connects again (once only after
    /// 4401 `reproof`).
    Reconnect {
        b: u8,
        c: u8,
    },
    /// A page load with the browser's newest pass (rule 11); its redirect,
    /// if any, is the browser's later actions.
    Load {
        b: u8,
        c: u8,
    },
    /// Rule 12: on browser `b`'s open socket, browser `from`'s pass.
    SocketRenew {
        b: u8,
        from: u8,
        pick: Pick,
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
    /// The app object hibernates and wakes: its memory is gone, its
    /// storage and its open sockets (each with its pass) are kept.
    Hibernate {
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

/// Whom a request was served as (rule 2), or that it waits for a renewal
/// in place (rule 11).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Credit {
    /// By its pass: credited to the pass's person and session.
    Pass,
    /// As an anonymous visitor's, with nothing of a pass.
    Visitor,
    Waiting,
    Refused,
}

/// What a page load gets (rule 11).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Loaded {
    Served,
    /// A re-proof: by way of the instance's origin for a tab of its own,
    /// in the background for a framed page, a new link pass for a link
    /// visitor.
    Redirect,
    /// Waits for a renewal in place (rule 11).
    Pending,
    Refused,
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
    /// Model only: whether shells send the answers the replica is written
    /// from, and check 14 runs. Off, a search spends no states on them.
    pub replica: bool,
    /// Model only: whether every code's address is read by everyone as
    /// soon as the code exists, with the state's SHA-256 beside it, so
    /// [`Action::RedeemLeaked`] may present it.
    pub leaks: bool,
    /// The codes read so far: clax, code, state.
    pub leaked: Vec<(u8, Pass, u32)>,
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
                        expires: SESSION_LIFE,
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
                makers: vec![LINK; n],
                replica: vec![Row::default(); n],
            },
            shells: (0..n)
                .map(|_| Shell {
                    shares: BTreeMap::new(),
                    open: false,
                    link: false,
                    down: false,
                    maker_rev: 0,
                    answered: 0,
                    generation: 0,
                    confirmed: 0,
                    ended: BTreeMap::new(),
                    ended_untold: BTreeSet::new(),
                    ended_persons: BTreeSet::new(),
                    persons: BTreeMap::new(),
                    recorded: BTreeSet::new(),
                    seq: 0,
                    last_open_seq: 0,
                    summary_ver: 0,
                    summary_acked: 0,
                    codes: BTreeMap::new(),
                    pending_first: BTreeSet::new(),
                    pending_answers: BTreeSet::new(),
                })
                .collect(),
            apps: (0..n)
                .map(|_| App {
                    generation: Some(0),
                    open: false,
                    ended: BTreeMap::new(),
                    sockets: BTreeSet::new(),
                    awaiting: None,
                    asked: BTreeSet::new(),
                    waiting: BTreeSet::new(),
                    visitor_sockets: BTreeSet::new(),
                    refused: BTreeSet::new(),
                    held_at: BTreeMap::new(),
                })
                .collect(),
            browsers: browsers
                .iter()
                .map(|&sid| Browser {
                    sid,
                    framed: false,
                    ticket: None,
                    passes: Vec::new(),
                    state: BTreeMap::new(),
                    background_at: 0,
                    reported_at: None,
                    reproving: BTreeSet::new(),
                    reconnect: BTreeMap::new(),
                    room_ended: BTreeSet::new(),
                })
                .collect(),
            net: Vec::new(),
            log: Log {
                confirmed_access_seq: vec![0; n],
                confirmed_close_seq: vec![0; n],
                notice_raises: vec![0; n],
                notice_news: vec![0; n],
                max_rev: BTreeMap::new(),
                app_learned: BTreeSet::new(),
                sign_out_gens: BTreeMap::new(),
                bad_renewals: BTreeSet::new(),
                took_from: BTreeSet::new(),
            },
            next_nonce: 0,
            replica: false,
            leaks: false,
            leaked: Vec::new(),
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
        if sh.down {
            return None;
        }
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
        if s.ended_at.is_some() || self.now >= s.expires {
            return None;
        }
        if !self.maker_up(c) {
            return None;
        }
        let rights = self.instance.persons[s.pid as usize].rights?;
        let share = *self.shells[c as usize].shares.get(&s.pid)?;
        Some(share.min(rights))
    }

    /// Rule 13's truth: whether clax `c`'s maker is on the instance.
    pub fn maker_up(&self, c: u8) -> bool {
        let m = self.instance.makers[c as usize];
        m == LINK || self.instance.persons[m as usize].rights.is_some()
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
                        open: !sh.down,
                    };
                    out.push(m);
                    self.answer(c, out);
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
                    self.answer(c, out);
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
            Action::Extend { s } => {
                let now = self.now;
                let x = &mut self.instance.sessions[s as usize];
                if x.ended_at.is_none() && now < x.expires {
                    x.expires += EXTENSION;
                }
                Ok(())
            }
            Action::LinkOn { c } => {
                let sh = &mut self.shells[c as usize];
                if !sh.link {
                    sh.link = true;
                    sh.seq += 1;
                    self.answer(c, out);
                }
                Ok(())
            }
            Action::LinkOff { c } => {
                let rules = self.rules;
                let sh = &mut self.shells[c as usize];
                if sh.link {
                    sh.link = false;
                    sh.seq += 1;
                    self.log.took_from.insert((c, LINK));
                    if !rules.break_link_off_without_raise {
                        sh.generation += 1;
                        sh.pending_answers.insert((sh.generation, sh.seq, false));
                        out.push(Msg::Gen {
                            c,
                            generation: sh.generation,
                            open: sh.open && !sh.down,
                        });
                    } else {
                        let slot = &mut self.log.confirmed_access_seq[c as usize];
                        *slot = (*slot).max(sh.seq);
                    }
                    self.answer(c, out);
                }
                Ok(())
            }
            Action::AskLinkPass { b, c } => {
                if self.browsers[b as usize].sid.is_none() {
                    let state = self.state_for(b, c);
                    out.push(Msg::LinkPassReq { b, c, state });
                }
                Ok(())
            }
            Action::Load { b, c } => {
                let pass = self.pick(b, c, Pick::Latest);
                let _ = self.load(c, b, pass, out)?;
                Ok(())
            }
            Action::SocketRenew { b, from, pick } => self.socket_renew(b, from, pick),
            Action::RedeemLeaked { b, c } => {
                let mine = self.browsers[b as usize].state.get(&c).map(|s| s.0);
                let Some(&(_, code, state)) = self
                    .leaked
                    .iter()
                    .rev()
                    .find(|(lc, _, st)| *lc == c && Some(*st) != mine)
                else {
                    return Ok(());
                };
                self.redeem(b, c, code, state)
            }
            Action::Background { b, c, lost } => {
                let now = self.now;
                let br = &mut self.browsers[b as usize];
                if !br.framed || br.sid.is_none() {
                    return Ok(());
                }
                if lost {
                    let recent = br.reported_at.is_some_and(|t| now - t < REPORT_GAP);
                    if recent || br.passes.iter().any(|p| p.cid == c) {
                        return Ok(());
                    }
                    br.reported_at = Some(now);
                } else {
                    if now - br.background_at < BACKGROUND {
                        return Ok(());
                    }
                    br.background_at = now;
                }
                br.reproving.insert(c);
                out.push(Msg::TicketReq { b });
                Ok(())
            }
            Action::LoseCookie { b, c } => {
                let br = &mut self.browsers[b as usize];
                if br.framed {
                    br.passes.retain(|p| p.cid != c);
                }
                Ok(())
            }
            Action::Reconnect { b, c } => self.reconnect(b, c, out),
            Action::LowerPerson { p } => {
                let lower = match self.instance.persons[p as usize].rights {
                    Some(Level::Edit) => Some(Level::View),
                    _ => None,
                };
                self.change_person(p, lower, out);
                Ok(())
            }
            Action::RaisePerson { p } => {
                let higher = match self.instance.persons[p as usize].rights {
                    None => Some(Level::View),
                    _ => Some(Level::Edit),
                };
                self.change_person(p, higher, out);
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
                    let state = self.state_for(b, c);
                    out.push(Msg::PassReq {
                        b,
                        c,
                        ticket,
                        old,
                        state,
                    });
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
                let pass = self.pick(b, c, Pick::Latest);
                match self.serve_credit(c, b, pass, false, out)? {
                    Credit::Pass => {
                        self.apps[c as usize].sockets.insert((b, pass.unwrap()));
                    }
                    Credit::Visitor => {
                        self.apps[c as usize].visitor_sockets.insert(b);
                    }
                    Credit::Waiting | Credit::Refused => {}
                }
                Ok(())
            }
            Action::SocketSend { b, c } => {
                if !self.rules.break_socket_time_only_at_alarm {
                    self.close_lapsed(c);
                }
                let socks: Vec<Pass> = self.apps[c as usize]
                    .sockets
                    .iter()
                    .filter(|(sb, _)| *sb == b)
                    .map(|(_, p)| *p)
                    .collect();
                let current = self.apps[c as usize].generation.unwrap_or(0);
                for p in socks {
                    // Rule 10: a socket waiting for its renewal carries nothing.
                    if p.generation < current && !self.rules.break_sockets_stay_open {
                        continue;
                    }
                    self.check_served(c, Some(&p))?;
                }
                if self.apps[c as usize].visitor_sockets.contains(&b) {
                    self.check_served(c, None)?;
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
            Action::Hibernate { c } => {
                let app = &mut self.apps[c as usize];
                app.asked.clear();
                app.waiting.clear();
                app.awaiting = None;
                Ok(())
            }
            Action::WipeApp { c } => {
                let app = &mut self.apps[c as usize];
                app.generation = None;
                app.open = false;
                app.ended.clear();
                app.sockets.clear();
                app.awaiting = None;
                app.asked.clear();
                app.waiting.clear();
                app.visitor_sockets.clear();
                app.refused.clear();
                app.held_at.clear();
                if !self.rules.break_app_reads_lost_generation_as_zero {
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
                        open: sh.open && !sh.down,
                    });
                }
                for &sid in &sh.ended_untold {
                    ms.push(Msg::AppEnded {
                        c,
                        sid,
                        at: sh.ended[&sid],
                    });
                }
                if self.replica && !self.rules.break_replica_not_resent && sh.answered < sh.seq {
                    ms.push(Msg::Answer { c, row: sh.row() });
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
            Action::AppAlarm { c } if !self.rules.break_asks_once => {
                self.close_lapsed(c);
                self.give_up(c);
                self.check_given_up(c)?;
                self.apps[c as usize].asked.clear();
                self.reask_sockets(c, out);
                if !self.rules.break_app_reads_lost_generation_as_zero
                    && self.apps[c as usize].generation.is_none()
                {
                    self.pull(c, out);
                }
                Ok(())
            }
            Action::AppAlarm { c } => {
                self.close_lapsed(c);
                self.give_up(c);
                if !self.rules.break_app_reads_lost_generation_as_zero
                    && self.apps[c as usize].generation.is_none()
                {
                    self.pull(c, out);
                }
                Ok(())
            }
            Action::Advance { minutes } => {
                self.now += minutes;
                let now = self.now;
                let rules = self.rules;
                // Codes past their life redeem nothing: forgotten, so that
                // states differ only in what matters.
                if !rules.break_code_outlives_life {
                    for sh in &mut self.shells {
                        sh.codes.retain(|_, (_, exp, _)| *exp > now);
                    }
                    let live: BTreeSet<(u8, Pass)> = self
                        .shells
                        .iter()
                        .enumerate()
                        .flat_map(|(c, sh)| sh.codes.keys().map(move |k| (c as u8, *k)))
                        .collect();
                    self.leaked.retain(|(c, k, _)| live.contains(&(*c, *k)));
                }
                for app in &mut self.apps {
                    app.ended.retain(|_, at| rules.app_keeps_ended(now, *at));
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
                self.apps[c as usize].asked.clear();
                self.apps[c as usize].waiting.clear();
                self.apps[c as usize].visitor_sockets.clear();
                self.apps[c as usize].held_at.clear();
            }
        }
    }

    /// Rule 8 and rule 13 at the instance: a person's rights changed, in
    /// one transaction with the notices it owes.
    fn change_person(&mut self, p: u8, rights: Rights, out: &mut Vec<Msg>) {
        let rules = self.rules;
        let person = &mut self.instance.persons[p as usize];
        let before = person.rights;
        if before == rights {
            return;
        }
        person.rights = rights;
        person.rev += 1;
        let rev = person.rev;
        if rights.is_none() {
            for c in 0..self.shells.len() as u8 {
                self.log.took_from.insert((c, p));
            }
        }
        let made: BTreeSet<u8> = self
            .instance
            .makers
            .iter()
            .enumerate()
            .filter(|(_, m)| **m == p)
            .map(|(c, _)| c as u8)
            .collect();
        // Rule 8: the claxen the gallery shows them (their own among them)
        // and those where rule 6 recorded a session of theirs. The first
        // draft owed it for a lowering only, where the gallery said.
        if rights < before || !rules.break_person_rights_by_gallery_only {
            let mut targets: BTreeSet<u8> = self
                .instance
                .gallery
                .iter()
                .enumerate()
                .filter(|(_, g)| g.1.contains(&p))
                .map(|(c, _)| c as u8)
                .collect();
            if !rules.break_person_rights_by_gallery_only {
                targets.extend(made.iter().copied());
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
                    rights,
                    nid,
                };
                self.instance.owed.insert(nid, m.clone());
                out.push(m);
            }
        }
        // Rule 13: removing a person takes down every clax they made;
        // reinstating them brings those back.
        if before.is_some() != rights.is_some() {
            for c in made {
                let nid = self.instance.next_nid;
                self.instance.next_nid += 1;
                let m = Msg::Maker {
                    c,
                    pid: p,
                    rev,
                    down: rights.is_none(),
                    nid,
                };
                self.instance.owed.insert(nid, m.clone());
                out.push(m);
            }
        }
    }

    /// Rule 13 at a shell: a notice that its maker was removed or
    /// reinstated, ignored if its revision is no larger than the one held.
    fn take_maker(
        &mut self,
        c: u8,
        pid: u8,
        rev: u32,
        down: bool,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let rules = self.rules;
        let sh = &mut self.shells[c as usize];
        let held = if rules.break_maker_shares_revision_slot {
            sh.persons.get(&pid).map(|x| x.0).unwrap_or(0)
        } else {
            sh.maker_rev
        };
        if rev <= held {
            return Ok(());
        }
        sh.maker_rev = rev;
        if rules.break_maker_shares_revision_slot {
            let rights = sh
                .persons
                .get(&pid)
                .map(|x| x.1)
                .unwrap_or(Some(Level::Edit));
            sh.persons.insert(pid, (rev, rights));
            let slot = self.log.max_rev.entry((c, pid)).or_insert(0);
            *slot = (*slot).max(rev);
        }
        let sh = &mut self.shells[c as usize];
        if down && !sh.down {
            let everyone = (0..self.instance.persons.len() as u8).chain([LINK]);
            self.log.took_from.extend(everyone.map(|p| (c, p)));
            let sh = &mut self.shells[c as usize];
            sh.down = true;
            sh.seq += 1;
            self.log.notice_news[c as usize] += 1;
            if rules.break_takedown_without_raise {
                let seq = sh.seq;
                let a = &mut self.log.confirmed_access_seq[c as usize];
                *a = (*a).max(seq);
                let z = &mut self.log.confirmed_close_seq[c as usize];
                *z = (*z).max(seq);
            } else {
                sh.generation += 1;
                sh.pending_answers.insert((sh.generation, sh.seq, false));
                sh.pending_answers.insert((sh.generation, sh.seq, true));
                self.log.notice_raises[c as usize] += 1;
                out.push(Msg::Gen {
                    c,
                    generation: sh.generation,
                    open: false,
                });
            }
        } else if !down && sh.down {
            sh.down = false;
            sh.seq += 1;
            if sh.open {
                sh.last_open_seq = sh.seq;
            }
            self.log.notice_news[c as usize] += 1;
            if !rules.break_reinstate_without_raise {
                sh.generation += 1;
                out.push(Msg::Gen {
                    c,
                    generation: sh.generation,
                    open: sh.open,
                });
            }
        }
        self.answer(c, out);
        Ok(())
    }

    /// The replica section at a shell: its answer to a change carries its
    /// record, its generation and its version (`seq`, raised by every
    /// change).
    fn answer(&mut self, c: u8, out: &mut Vec<Msg>) {
        if !self.replica {
            return;
        }
        let sh = &self.shells[c as usize];
        out.push(Msg::Answer { c, row: sh.row() });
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
        if level.is_none() {
            self.log.took_from.insert((c, p));
        }
        let sh = &mut self.shells[c as usize];
        let mut gen_msg = None;
        if takes_away {
            sh.generation += 1;
            sh.pending_answers.insert((sh.generation, sh.seq, false));
            gen_msg = Some(Msg::Gen {
                c,
                generation: sh.generation,
                open: sh.open && !sh.down,
            });
        }
        out.push(summary);
        if let Some(m) = gen_msg {
            out.push(m);
        }
        self.answer(c, out);
        Ok(())
    }

    /// The app object's decision on one request (rule 2).
    fn serve(
        &mut self,
        c: u8,
        b: u8,
        pass: Option<Pass>,
        write: bool,
        out: &mut Vec<Msg>,
    ) -> Result<bool, Violation> {
        Ok(matches!(
            self.serve_credit(c, b, pass, write, out)?,
            Credit::Pass | Credit::Visitor
        ))
    }

    /// Rule 2 and rule 11 at clax `c`'s app object, for a request from
    /// browser `b`: whom it was served as, or that it waits for a renewal.
    fn serve_credit(
        &mut self,
        c: u8,
        b: u8,
        pass: Option<Pass>,
        write: bool,
        out: &mut Vec<Msg>,
    ) -> Result<Credit, Violation> {
        if self.rules.break_app_asks_instance
            && let Some(p) = &pass
        {
            out.push(Msg::LiveCheck { sid: p.sid });
        }
        let Some(served) = self.decide(c, pass.as_ref(), write) else {
            self.pull(c, out);
            return Ok(Credit::Refused);
        };
        if served {
            self.check_served(c, pass.as_ref())?;
            return Ok(if pass.is_some() {
                Credit::Pass
            } else {
                Credit::Visitor
            });
        }
        let Some(p) = pass else {
            return Ok(Credit::Refused);
        };
        if self.ask_renewal(c, b, p, write, out) && self.renewal_in_flight(&p, out) {
            return Ok(Credit::Waiting);
        }
        self.as_visitor(c, &p, write)
    }

    /// Rule 2: while the site is open, a request whose pass is refused,
    /// after any renewal, is an anonymous visitor's.
    fn as_visitor(&mut self, c: u8, p: &Pass, write: bool) -> Result<Credit, Violation> {
        if self.rules.break_refused_pass_not_visitor || self.decide(c, None, write) != Some(true) {
            return Ok(Credit::Refused);
        }
        if self.rules.break_visitor_keeps_identity {
            self.check_served(c, Some(p))?;
        } else {
            self.check_served(c, None)?;
        }
        Ok(Credit::Visitor)
    }

    /// Whether a renewal of `p` is asked or answered on the network.
    fn renewal_in_flight(&self, p: &Pass, out: &[Msg]) -> bool {
        out.iter()
            .chain(self.net.iter())
            .any(|m| matches!(m, Msg::AppRenew { pass, .. } | Msg::AppRenewed { old: pass, .. } if pass == p))
    }

    /// Rule 11: a pass refused only for a smaller generation is renewed in
    /// place; the app object asks once for a given pass and generation.
    /// Whether it asked.
    fn ask_renewal(&mut self, c: u8, b: u8, p: Pass, write: bool, out: &mut Vec<Msg>) -> bool {
        if self.rules.break_no_renewal_in_place
            || !self.stale_only(c, &p, write)
            || self.apps[c as usize].refused.contains(&p)
        {
            return false;
        }
        let app = &mut self.apps[c as usize];
        let Some(generation) = app.generation else {
            return false;
        };
        if app.asked.insert((p, generation)) {
            let m = Msg::AppRenew {
                c,
                b,
                pass: p,
                generation,
                write,
            };
            if !self.net.contains(&m) && !out.contains(&m) {
                out.push(m);
            }
        }
        true
    }

    /// Rule 10 at a larger generation: each socket whose pass carries a
    /// smaller one waits for its pass's renewal in place (rule 11); one the
    /// app object would refuse for any other reason is closed.
    fn sockets_at_generation(
        &mut self,
        c: u8,
        generation: u32,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let stale: Vec<(u8, Pass)> = self.apps[c as usize]
            .sockets
            .iter()
            .filter(|(_, p)| p.generation < generation)
            .copied()
            .collect();
        for (b, p) in stale {
            if self.rules.break_sockets_close_on_generation
                || !self.ask_renewal(c, b, p, false, out)
            {
                self.close_socket(c, b, p)?;
            } else {
                let now = self.now;
                let app = &mut self.apps[c as usize];
                app.held_at.entry((b, p)).or_insert(now);
                if self.rules.break_socket_wait_in_memory {
                    app.waiting.insert((b, p));
                }
            }
        }
        Ok(())
    }

    /// Rule 10 at the app object's alarm (and, unless
    /// [`Rules::break_socket_time_only_at_alarm`], at each message): a
    /// socket whose session expired closes; one past the hard limit closes
    /// 4401 `reproof`.
    fn close_lapsed(&mut self, c: u8) {
        let now = self.now;
        let rules = self.rules;
        let lapsed: Vec<(u8, Pass)> = self.apps[c as usize]
            .sockets
            .iter()
            .filter(|(_, p)| {
                (!rules.break_app_ignores_hard_limit && now - p.proved > HARD)
                    || (!p.link && !rules.break_socket_outlives_expiry && now >= p.expires)
            })
            .copied()
            .collect();
        for (b, p) in lapsed {
            let app = &mut self.apps[c as usize];
            app.sockets.remove(&(b, p));
            app.held_at.remove(&(b, p));
            app.waiting.remove(&(b, p));
            if now - p.proved > HARD {
                self.browsers[b as usize].reconnect.insert(c, true);
            } else if app.open && !rules.break_refused_pass_not_visitor {
                app.visitor_sockets.insert(b);
            }
        }
    }

    /// Rule 10 at the app object's alarm: a socket held for the give-up
    /// limit closes 1013, for the page to connect again.
    fn give_up(&mut self, c: u8) {
        if self.rules.break_held_never_gives_up {
            return;
        }
        let now = self.now;
        let app = &mut self.apps[c as usize];
        let Some(g) = app.generation else {
            return;
        };
        let over: Vec<(u8, Pass)> = app
            .sockets
            .iter()
            .filter(|(_, p)| p.generation < g)
            .filter(|s| app.held_at.get(s).is_some_and(|t| now - t >= GIVE_UP))
            .copied()
            .collect();
        for s in over {
            app.sockets.remove(&s);
            app.held_at.remove(&s);
            app.waiting.remove(&s);
            self.browsers[s.0 as usize]
                .reconnect
                .entry(c)
                .or_insert(false);
        }
    }

    /// Check 21: once the app object's alarm has rung, no socket is held
    /// for the give-up limit or longer.
    fn check_given_up(&self, c: u8) -> Result<(), Violation> {
        let app = &self.apps[c as usize];
        let Some(g) = app.generation else {
            return Ok(());
        };
        for s in app.sockets.iter().filter(|(_, p)| p.generation < g) {
            if app.held_at.get(s).is_some_and(|t| self.now - t >= GIVE_UP) {
                return Err(v(
                    21,
                    format!(
                        "browser {}'s socket at clax {c} is still held at {}, past the give-up limit, after its object's alarm rang",
                        s.0, self.now
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Rule 10 at a page: a socket that closed 1013 or 4401 `reproof`
    /// connects again with the pass its browser holds now; after 4401, a
    /// refusal ends the room (until, in a framed page, its shell's next
    /// hand-off lands).
    fn reconnect(&mut self, b: u8, c: u8, out: &mut Vec<Msg>) -> Result<(), Violation> {
        let Some(reproof) = self.browsers[b as usize].reconnect.remove(&c) else {
            return Ok(());
        };
        let pass = self.pick(b, c, Pick::Latest);
        match self.serve_credit(c, b, pass, false, out)? {
            Credit::Pass => {
                self.apps[c as usize].sockets.insert((b, pass.unwrap()));
            }
            Credit::Visitor => {
                self.apps[c as usize].visitor_sockets.insert(b);
            }
            // The connection waits for the renewal; the page tries again.
            Credit::Waiting => {
                self.browsers[b as usize].reconnect.insert(c, reproof);
            }
            Credit::Refused if reproof => {
                self.browsers[b as usize].room_ended.insert(c);
            }
            Credit::Refused => {
                self.browsers[b as usize].reconnect.insert(c, false);
            }
        }
        Ok(())
    }

    /// Rule 10 at the answer to a socket's renewal: a renewed pass goes on
    /// (waiting again if a second change came in between), a refused one is
    /// closed.
    fn socket_answer(
        &mut self,
        c: u8,
        old: Pass,
        new: Option<Pass>,
        asked_at: u32,
        out: &mut Vec<Msg>,
    ) -> Result<(), Violation> {
        let current = self.apps[c as usize].generation.unwrap_or(0);
        let late = asked_at < current;
        let held: Vec<u8> = self.apps[c as usize]
            .sockets
            .iter()
            .filter(|(_, p)| *p == old)
            .map(|(b, _)| *b)
            .collect();
        for b in held {
            let app = &mut self.apps[c as usize];
            app.waiting.remove(&(b, old));
            let Some(n) = new else {
                if late
                    && !self.rules.break_late_refusal_closes
                    && self.ask_renewal(c, b, old, false, out)
                {
                    continue;
                }
                if late && self.still_admitted(c, &old) {
                    return Err(v(
                        18,
                        format!(
                            "clax {c}'s app object closed browser {b}'s socket of {old:?} on a refusal asked at generation {asked_at}, though it now holds {current} and the record admits the holder"
                        ),
                    ));
                }
                self.close_socket(c, b, old)?;
                continue;
            };
            if self.decide(c, Some(&n), false) == Some(true) {
                let app = &mut self.apps[c as usize];
                app.sockets.remove(&(b, old));
                app.held_at.remove(&(b, old));
                app.sockets.insert((b, n));
            } else if self.stale_only(c, &n, false) {
                let now = self.now;
                let app = &mut self.apps[c as usize];
                app.sockets.remove(&(b, old));
                let since = app.held_at.remove(&(b, old)).unwrap_or(now);
                app.held_at.insert((b, n), since);
                app.sockets.insert((b, n));
                if self.rules.break_socket_wait_in_memory {
                    self.apps[c as usize].waiting.insert((b, n));
                }
                self.ask_renewal(c, b, n, false, out);
            } else {
                self.close_socket(c, b, old)?;
            }
        }
        Ok(())
    }

    /// Rule 11's "asks again if no answer comes", for the sockets still
    /// waiting: every socket whose pass carries a smaller generation than
    /// the one in storage, or under [`Rules::break_socket_wait_in_memory`]
    /// those it remembers.
    fn reask_sockets(&mut self, c: u8, out: &mut Vec<Msg>) {
        let Some(g) = self.apps[c as usize].generation else {
            return;
        };
        let app = &self.apps[c as usize];
        let waiting: Vec<(u8, Pass)> = app
            .sockets
            .iter()
            .filter(|(_, p)| p.generation < g)
            .filter(|s| !self.rules.break_socket_wait_in_memory || app.waiting.contains(s))
            .copied()
            .collect();
        for (b, p) in waiting {
            self.ask_renewal(c, b, p, false, out);
        }
    }

    /// Closes a socket for a refused renewal or a larger generation; check
    /// 16: never one of a person still admitted, whose access no change has
    /// taken, with a pass within the re-proof limit and its session's
    /// expiry.
    fn close_socket(&mut self, c: u8, b: u8, p: Pass) -> Result<(), Violation> {
        let rules = self.rules;
        let reproof = self.now - p.proved > REPROOF;
        let app = &mut self.apps[c as usize];
        app.sockets.remove(&(b, p));
        app.waiting.remove(&(b, p));
        app.held_at.remove(&(b, p));
        if reproof {
            // 4401 `reproof`: the page connects once more.
            self.browsers[b as usize].reconnect.insert(c, true);
        } else if app.open && !rules.break_refused_pass_not_visitor {
            // Rule 2: on an open site it goes on as a visitor's.
            app.visitor_sockets.insert(b);
        }
        if self.still_admitted(c, &p) && !self.log.took_from.contains(&(c, p.pid)) {
            return Err(v(
                16,
                format!(
                    "clax {c}'s app object closed browser {b}'s socket of {p:?}, whose holder is still admitted"
                ),
            ));
        }
        Ok(())
    }

    /// Whether the record admits `p`'s holder to clax `c`, with `p` within
    /// the re-proof limit and its session's expiry.
    fn still_admitted(&self, c: u8, p: &Pass) -> bool {
        let admitted = if p.link {
            self.shells[c as usize].link && self.maker_up(c)
        } else {
            self.truly_admitted(c, p.sid).is_some()
        };
        admitted && self.now - p.proved <= REPROOF && (p.link || self.now < p.expires)
    }

    /// Whether `p` is refused at clax `c` only for a smaller generation, or
    /// (rule 11) for a write that needs a higher level than it carries:
    /// what a renewal in place may cure.
    fn stale_only(&self, c: u8, p: &Pass, write: bool) -> bool {
        let app = &self.apps[c as usize];
        let stale = app.generation.is_some_and(|g| p.generation < g);
        let low = write && p.level < Level::Edit && !self.rules.break_no_level_renewal;
        (stale || low) && self.decide_by(c, Some(p), write && !low, true) == Some(true)
    }

    /// Rule 11 at clax `c`'s app object: a page load by browser `b` with
    /// `pass`. A ticket is needed past the re-proof limit or once the
    /// pass's session expiry has passed: a redirect.
    fn load(
        &mut self,
        c: u8,
        b: u8,
        pass: Option<Pass>,
        out: &mut Vec<Msg>,
    ) -> Result<Loaded, Violation> {
        let Some(p) = pass else {
            return Ok(Loaded::Redirect);
        };
        if self.apps[c as usize].generation.is_some()
            && !self.rules.break_load_never_redirects
            && (self.now - p.proved > REPROOF || (!p.link && self.now >= p.expires))
        {
            return Ok(Loaded::Redirect);
        }
        if self.serve(c, b, Some(p), false, out)? {
            return Ok(Loaded::Served);
        }
        if out.iter().any(|m| matches!(m, Msg::AppRenew { pass, .. } if *pass == p))
            || self
                .net
                .iter()
                .any(|m| matches!(m, Msg::AppRenew { pass, .. } | Msg::AppRenewed { old: pass, .. } if *pass == p))
        {
            return Ok(Loaded::Pending);
        }
        Ok(Loaded::Refused)
    }

    /// Rule 12: browser `from`'s pass presented on browser `b`'s open
    /// sockets at each clax.
    fn socket_renew(&mut self, b: u8, from: u8, pick: Pick) -> Result<(), Violation> {
        for c in 0..self.apps.len() as u8 {
            let Some(new) = self.pick(from, c, pick) else {
                continue;
            };
            let socks: Vec<(u8, Pass)> = self.apps[c as usize]
                .sockets
                .iter()
                .filter(|(sb, _)| *sb == b)
                .copied()
                .collect();
            for (sb, old) in socks {
                let takes = if self.rules.break_socket_takes_any_pass {
                    true
                } else {
                    old.link == new.link
                        && old.sid == new.sid
                        && (new.issued, new.seq) > (old.issued, old.seq)
                        && self.decide(c, Some(&new), false) == Some(true)
                };
                if !takes {
                    continue;
                }
                let app = &mut self.apps[c as usize];
                app.sockets.remove(&(sb, old));
                app.sockets.insert((sb, new));
                if old.link != new.link || old.sid != new.sid {
                    return Err(v(
                        9,
                        format!("browser {b}'s socket at clax {c}, of {old:?}, took {new:?}"),
                    ));
                }
                if (new.issued, new.seq) < (old.issued, old.seq) {
                    return Err(v(
                        9,
                        format!(
                            "browser {b}'s socket at clax {c}, of {old:?}, took the older {new:?}"
                        ),
                    ));
                }
                if !new.link && app.ended.contains_key(&new.sid) {
                    return Err(v(
                        9,
                        format!(
                            "browser {b}'s socket at clax {c} took a pass of session {}, which its app object knows ended",
                            new.sid
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Rule 2 at clax `c`'s app object: whether it serves a request with
    /// `pass`; `None` if it has no generation and serves nothing.
    fn decide(&self, c: u8, pass: Option<&Pass>, write: bool) -> Option<bool> {
        self.decide_by(c, pass, write, false)
    }

    /// [`World::decide`], or with `any_generation` as if the pass's
    /// generation were current.
    fn decide_by(
        &self,
        c: u8,
        pass: Option<&Pass>,
        write: bool,
        any_generation: bool,
    ) -> Option<bool> {
        let app = &self.apps[c as usize];
        let current = if !self.rules.break_app_reads_lost_generation_as_zero {
            app.generation
        } else {
            Some(app.generation.unwrap_or(0))
        }?;
        Some(match pass {
            Some(p) => {
                p.cid == c
                    && (any_generation || p.generation >= current)
                    && (self.rules.break_app_ignores_hard_limit || self.now - p.proved <= HARD)
                    && (p.link || !app.ended.contains_key(&p.sid))
                    && (p.link || self.rules.break_app_ignores_expiry || self.now < p.expires)
                    && (!write || p.level == Level::Edit)
            }
            None => app.open && !write,
        })
    }

    /// What a sign-out of the sessions `except` must leave alone at clax
    /// `c`'s app object: every pass of another session a browser holds
    /// that is served now, and every socket of another session.
    fn others(&self, c: u8, except: &BTreeSet<u8>) -> (Vec<Pass>, Vec<(u8, Pass)>) {
        let passes = self
            .browsers
            .iter()
            .flat_map(|b| b.passes.iter())
            .filter(|p| p.cid == c && !except.contains(&p.sid))
            .filter(|p| self.decide(c, Some(p), false) == Some(true))
            .copied()
            .collect();
        let sockets = self.apps[c as usize]
            .sockets
            .iter()
            .filter(|(_, p)| !except.contains(&p.sid))
            .copied()
            .collect();
        (passes, sockets)
    }

    /// Check 6: after a step caused by the sign-out of `except` alone, what
    /// [`World::others`] found before is still served and open.
    fn isolated(
        &self,
        c: u8,
        except: &BTreeSet<u8>,
        before: (Vec<Pass>, Vec<(u8, Pass)>),
    ) -> Result<(), Violation> {
        for p in before.0 {
            if self.decide(c, Some(&p), false) != Some(true) {
                return Err(v(
                    6,
                    format!(
                        "the sign-out of session {except:?} made clax {c}'s app object refuse session {}'s {p:?}",
                        p.sid
                    ),
                ));
            }
        }
        for s in before.1 {
            if !self.apps[c as usize].sockets.contains(&s) {
                return Err(v(
                    6,
                    format!(
                        "the sign-out of session {except:?} closed session {}'s socket at clax {c}",
                        s.1.sid
                    ),
                ));
            }
        }
        Ok(())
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
                if p.link {
                    return Ok(());
                }
                let expires = self.instance.sessions[p.sid as usize].expires;
                if self.now >= expires {
                    return Err(v(
                        10,
                        format!(
                            "served a pass of session {} at {}, which expired at {expires}",
                            p.sid, self.now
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
                if self.log.app_learned.contains(&(c, p.sid)) {
                    return Err(v(
                        7,
                        format!(
                            "clax {c}'s app object served a pass of session {} after it took the session's end, at {} with proved {}",
                            p.sid, self.now, p.proved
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
                if s.ended_at.is_none() && self.now < s.expires && person.rights.is_some() {
                    let ticket = Ticket {
                        sid,
                        pid: s.pid,
                        issued: self.now,
                        expires: s.expires,
                        person: (!self.rules.break_person_rights_by_gallery_only)
                            .then_some((person.rev, person.rights)),
                    };
                    out.push(Msg::TicketResp { b, ticket });
                }
                Ok(())
            }
            Msg::TicketResp { b, ticket } => {
                let br = &mut self.browsers[b as usize];
                br.ticket = Some(ticket);
                // Rule 11: a framed page's background hand-off goes on.
                let claxen = std::mem::take(&mut br.reproving);
                for c in claxen {
                    let state = self.state_for(b, c);
                    out.push(Msg::PassReq {
                        b,
                        c,
                        ticket: Some(ticket),
                        old: None,
                        state,
                    });
                }
                Ok(())
            }
            Msg::PassReq {
                b,
                c,
                ticket,
                old,
                state,
            } => self.shell_pass(c, b, ticket, old, state, out),
            Msg::PassResp { b, pass } => {
                self.keep_pass(b, pass);
                Ok(())
            }
            Msg::Code { b, c, code, state } => self.redeem(b, c, code, state),
            Msg::Record {
                c,
                b,
                ticket,
                state,
            } => {
                let s = &self.instance.sessions[ticket.sid as usize];
                let person = &self.instance.persons[s.pid as usize];
                let ok = s.ended_at.is_none() && person.rights.is_some();
                let info = (!self.rules.break_person_rights_by_gallery_only)
                    .then_some((person.rev, person.rights));
                if ok {
                    self.instance.recorded.insert((ticket.sid, c));
                }
                out.push(Msg::Recorded {
                    c,
                    b,
                    ticket,
                    state,
                    ok,
                    person: info,
                });
                Ok(())
            }
            Msg::Recorded {
                c,
                b,
                ticket,
                state,
                ok,
                person,
            } => {
                let sh = &mut self.shells[c as usize];
                if !sh.pending_first.remove(&(b, ticket, state)) || !ok {
                    return Ok(());
                }
                sh.recorded.insert(ticket.sid);
                if let Some((rev, rights)) = person {
                    self.take_person(c, ticket.pid, rev, rights, out)?;
                }
                if !self.rules.break_first_pass_after_ticket_expires
                    && self.now - ticket.issued > TICKET_LIFE
                {
                    return Ok(());
                }
                if self.ended_here(c, ticket.sid, ticket.pid) {
                    return Ok(());
                }
                let Some(level) = self.admits(c, ticket.pid) else {
                    return Ok(());
                };
                self.issue(
                    c,
                    b,
                    ticket.sid,
                    ticket.pid,
                    level,
                    (ticket.issued, ticket.expires),
                    state,
                    out,
                )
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
                let app = &self.apps[c as usize];
                let take = match (app.generation, &m) {
                    (None, Msg::GenReply { nonce, .. }) => app.awaiting == Some(*nonce),
                    (None, _) => rules.break_app_reads_lost_generation_as_zero && generation > 0,
                    (Some(g), _) => generation > g || rules.break_app_takes_any_generation,
                };
                // Check 6: a step from generation g to a larger one that only
                // sign-outs raised.
                let by_sign_out: Option<BTreeSet<u8>> = match app.generation {
                    Some(g) if take && generation > g => (g + 1..=generation)
                        .map(|x| self.log.sign_out_gens.get(&(c, x)).copied())
                        .collect(),
                    _ => None,
                };
                let before = by_sign_out.as_ref().map(|e| self.others(c, e));
                let now = self.now;
                let app = &mut self.apps[c as usize];
                if take {
                    app.awaiting = None;
                    app.generation = Some(generation);
                    app.open = open;
                    if let Msg::GenReply { ended, .. } = &m {
                        for &(sid, at) in ended {
                            if rules.app_keeps_ended(now, at) {
                                app.ended.entry(sid).or_insert(at);
                                self.log.app_learned.insert((c, sid));
                            }
                        }
                    }
                }
                if take {
                    if !open && !rules.break_visitor_sockets_outlive_close {
                        self.apps[c as usize].visitor_sockets.clear();
                    }
                    self.sockets_at_generation(c, generation, out)?;
                }
                if let Some(g) = self.apps[c as usize].generation {
                    out.push(Msg::GenAck { c, generation: g });
                }
                if let (Some(e), Some(b)) = (by_sign_out, before) {
                    self.isolated(c, &e, b)?;
                }
                Ok(())
            }
            Msg::AppEnded { c, sid, at } => {
                let now = self.now;
                if self.rules.app_keeps_ended(now, at)
                    && !self.apps[c as usize].ended.contains_key(&sid)
                    && !(self.rules.break_erased_app_ignores_ended
                        && self.apps[c as usize].generation.is_none())
                {
                    let except = BTreeSet::from([sid]);
                    let before = self.others(c, &except);
                    let app = &mut self.apps[c as usize];
                    app.ended.insert(sid, at);
                    let gone: Vec<(u8, Pass)> = app
                        .sockets
                        .iter()
                        .filter(|(_, p)| p.sid == sid)
                        .copied()
                        .collect();
                    for s in gone {
                        app.sockets.remove(&s);
                        if app.open && !self.rules.break_refused_pass_not_visitor {
                            app.visitor_sockets.insert(s.0);
                        }
                    }
                    self.log.app_learned.insert((c, sid));
                    self.isolated(c, &except, before)?;
                }
                out.push(Msg::AppEndedAck { c, sid });
                Ok(())
            }
            Msg::AppEndedAck { c, sid } => {
                self.shells[c as usize].ended_untold.remove(&sid);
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
                let rules = self.rules;
                let now = self.now;
                let ended =
                    if rules.break_reply_omits_ended || rules.break_sign_out_raises_generation {
                        Vec::new()
                    } else {
                        sh.ended
                            .iter()
                            .filter(|(_, at)| rules.app_keeps_ended(now, **at))
                            .map(|(s, at)| (*s, *at))
                            .collect()
                    };
                out.push(Msg::GenReply {
                    c,
                    generation: sh.generation,
                    open: sh.open && !sh.down,
                    nonce,
                    ended,
                });
                Ok(())
            }
            Msg::Ended { c, sid, pid, nid } => {
                let rules = self.rules;
                let now = self.now;
                // Check 6 at the shell: which other sessions it refuses.
                let others: Vec<(u8, u8)> = self
                    .instance
                    .sessions
                    .iter()
                    .enumerate()
                    .map(|(s, x)| (s as u8, x.pid))
                    .filter(|(s, _)| *s != sid)
                    .collect();
                let refused_before: Vec<bool> = others
                    .iter()
                    .map(|(s, p)| self.ended_here(c, *s, *p))
                    .collect();
                let sh = &mut self.shells[c as usize];
                let news = !sh.ended.contains_key(&sid);
                if news {
                    sh.ended.insert(sid, now);
                }
                if rules.break_ended_by_person {
                    sh.ended_persons.insert(pid);
                }
                if rules.break_sign_out_raises_generation {
                    if news || rules.break_sign_out_raises_each_time {
                        sh.generation += 1;
                        self.log.sign_out_gens.insert((c, sh.generation), sid);
                        self.log.notice_raises[c as usize] += 1;
                        out.push(Msg::Gen {
                            c,
                            generation: sh.generation,
                            open: sh.open && !sh.down,
                        });
                    }
                } else if news {
                    if !rules.break_app_told_once {
                        sh.ended_untold.insert(sid);
                    }
                    out.push(Msg::AppEnded { c, sid, at: now });
                }
                if news {
                    self.log.notice_news[c as usize] += 1;
                }
                out.push(Msg::NoticeAck { nid });
                for ((s, p), before) in others.iter().zip(refused_before) {
                    if !before && self.ended_here(c, *s, *p) {
                        return Err(v(
                            6,
                            format!(
                                "the sign-out of session {sid} made clax {c}'s shell refuse session {s}"
                            ),
                        ));
                    }
                }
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
            Msg::AppRenew {
                c,
                b,
                pass: o,
                write,
                generation,
            } => {
                let new = self.renew_in_place(c, o)?;
                out.push(Msg::AppRenewed {
                    c,
                    b,
                    old: o,
                    new,
                    write,
                    asked_at: generation,
                });
                Ok(())
            }
            Msg::AppRenewed {
                c,
                b,
                old,
                new,
                write,
                asked_at,
            } => {
                if self.apps[c as usize].generation.is_none() {
                    return Ok(());
                }
                self.socket_answer(c, old, new, asked_at, out)?;
                let Some(n) = new else {
                    if self.rules.break_app_caches_refusal {
                        self.apps[c as usize].refused.insert(old);
                    }
                    self.as_visitor(c, &old, write)?;
                    return Ok(());
                };
                let serves = self.rules.break_app_serves_answer_unchecked
                    || self.decide(c, Some(&n), write) == Some(true);
                if serves {
                    if self.log.bad_renewals.contains(&n) {
                        return Err(v(
                            11,
                            format!(
                                "clax {c}'s app object served {n:?}, renewed in place though its shell's record did not admit it, or its session was known ended, expired or past re-proof"
                            ),
                        ));
                    }
                    self.check_served(c, Some(&n))?;
                    out.push(Msg::PassResp { b, pass: n });
                } else {
                    // Rule 11: a renewal for a write whose pass is no
                    // higher is refused; one overtaken by a second change
                    // is asked again.
                    let no_higher = write && n.level <= old.level;
                    let current = self.apps[c as usize].generation.unwrap_or(0);
                    if (no_higher && n.generation >= current)
                        || !self.ask_renewal(c, b, n, write, out)
                    {
                        self.as_visitor(c, &n, write)?;
                    }
                }
                Ok(())
            }
            Msg::Maker {
                c,
                pid,
                rev,
                down,
                nid,
            } => {
                self.take_maker(c, pid, rev, down, out)?;
                out.push(Msg::NoticeAck { nid });
                self.check_notices(c)
            }
            Msg::Answer { c, row } => {
                let rules = self.rules;
                let held = &mut self.instance.replica[c as usize];
                let take = if !rules.break_replica_by_generation {
                    row.version > held.version
                } else {
                    row.generation >= held.generation
                };
                let version = row.version;
                if take {
                    *held = row;
                }
                if !rules.break_replica_not_resent {
                    out.push(Msg::AnswerAck { c, version });
                }
                Ok(())
            }
            Msg::AnswerAck { c, version } => {
                let sh = &mut self.shells[c as usize];
                sh.answered = sh.answered.max(version);
                Ok(())
            }
            Msg::LinkPassReq { b, c, state } => {
                self.issue_link(c, b, state, out);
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
                    open: sh.open && !sh.down,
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
        if raises > news {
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
        sh.ended.contains_key(&sid)
            || (self.rules.break_ended_by_person && sh.ended_persons.contains(&pid))
    }

    /// Rule 5 and rule 6 at a shell.
    fn shell_pass(
        &mut self,
        c: u8,
        b: u8,
        ticket: Option<Ticket>,
        old: Option<Pass>,
        state: u32,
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
            (Some(t), _) => (t.issued, t.expires),
            (None, Some(o)) => {
                if now - o.proved > REPROOF && !self.rules.break_renew_ignores_reproof {
                    return Ok(());
                }
                (o.proved, o.expires)
            }
            (None, None) => unreachable!(),
        };
        if !self.shells[c as usize].recorded.contains(&sid) {
            let Some(t) = ticket else { return Ok(()) };
            self.shells[c as usize].pending_first.insert((b, t, state));
            out.push(Msg::Record {
                c,
                b,
                ticket: t,
                state,
            });
            return Ok(());
        }
        self.issue(c, b, sid, pid, level, proved, state, out)
    }

    #[allow(clippy::too_many_arguments)]
    fn issue(
        &mut self,
        c: u8,
        b: u8,
        sid: u8,
        pid: u8,
        level: Level,
        (proved, expires): (Time, Time),
        state: u32,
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
            expires,
            link: false,
            issued: self.now,
            seq: sh.seq,
            to: b,
        };
        self.hold(c, b, pass, state, out);
        Ok(())
    }

    /// The hand-off at a shell: holds `pass` under a fresh code bound to
    /// `state` for [`CODE_LIFE`], and sends browser `b` the code.
    fn hold(&mut self, c: u8, b: u8, pass: Pass, state: u32, out: &mut Vec<Msg>) {
        let expires = self.now + CODE_LIFE;
        self.shells[c as usize]
            .codes
            .insert(pass, (state, expires, false));
        if self.leaks {
            self.leaked.push((c, pass, state));
        }
        out.push(Msg::Code {
            b,
            c,
            code: pass,
            state,
        });
    }

    /// The hand-off at a browser: its state secret at clax `c`'s site, the
    /// one it holds while more than half its life is left, else a new one
    /// the site issues (and sets in place of the old).
    fn state_for(&mut self, b: u8, c: u8) -> u32 {
        let now = self.now;
        if let Some(&(s, at)) = self.browsers[b as usize].state.get(&c)
            && now - at < STATE_LIFE / 2
        {
            return s;
        }
        // A secret is random; the model names it by its browser and time.
        let s = ((b as u32) << 24) | now;
        self.browsers[b as usize].state.insert(c, (s, now));
        s
    }

    /// The hand-off at clax `c`'s site: browser `b` presents `code` with
    /// the state's SHA-256 its address carried. The site spends the code
    /// whatever follows, and sets its pass as the browser's cookie only
    /// beside a state cookie it issued within [`STATE_LIFE`] whose hash is
    /// `state`.
    fn redeem(&mut self, b: u8, c: u8, code: Pass, state: u32) -> Result<(), Violation> {
        let now = self.now;
        let rules = self.rules;
        let sh = &mut self.shells[c as usize];
        let Some(&(bound, expires, set)) = sh.codes.get(&code) else {
            return Ok(());
        };
        let pass = code;
        if rules.break_code_reusable {
            sh.codes.insert(code, (bound, expires, true));
        } else {
            sh.codes.remove(&code);
        }
        if (now >= expires && !rules.break_code_outlives_life) || bound != state {
            return Ok(());
        }
        let held = self.browsers[b as usize].state.get(&c).copied();
        let ok = rules.break_site_ignores_state
            || held.is_some_and(|(s, at)| s == state && now - at <= STATE_LIFE);
        if !ok {
            return Ok(());
        }
        if set || now >= expires {
            return Err(v(
                20,
                format!(
                    "clax {c}'s site set the pass of a code it had read before, or past its life, at {now}: {pass:?}"
                ),
            ));
        }
        if pass.to != b {
            return Err(v(
                19,
                format!(
                    "browser {b} was set {pass:?}, handed off to browser {}",
                    pass.to
                ),
            ));
        }
        self.keep_pass(b, pass);
        let br = &mut self.browsers[b as usize];
        if br.framed && !rules.break_room_ends_after_one_reconnect && br.room_ended.remove(&c) {
            br.reconnect.insert(c, true);
        }
        Ok(())
    }

    /// Browser `b` keeps `pass` as its site cookie.
    fn keep_pass(&mut self, b: u8, pass: Pass) {
        let ps = &mut self.browsers[b as usize].passes;
        if !ps.contains(&pass) {
            ps.push(pass);
            ps.sort_by_key(|p| (p.issued, p.seq, p.generation, p.level));
            if ps.len() > 3 {
                ps.remove(1);
            }
        }
    }

    /// Rule 11 at a shell: renews `o` in place by rule 5, with no ticket;
    /// a link pass by the link being on.
    fn renew_in_place(&mut self, c: u8, o: Pass) -> Result<Option<Pass>, Violation> {
        let now = self.now;
        let rules = self.rules;
        if o.cid != c {
            return Ok(None);
        }
        if o.link {
            let sh = &self.shells[c as usize];
            if !sh.link || sh.down {
                return Ok(None);
            }
            return Ok(Some(Pass {
                generation: sh.generation,
                proved: now,
                issued: now,
                seq: sh.seq,
                ..o
            }));
        }
        let sh = &self.shells[c as usize];
        let session_ok = !self.ended_here(c, o.sid, o.pid)
            && now < o.expires
            && now - o.proved <= REPROOF
            && sh.recorded.contains(&o.sid);
        let admitted = self.admits(c, o.pid);
        let level = if rules.break_renew_in_place_ignores_record {
            Some(o.level)
        } else {
            admitted
        };
        let Some(level) = level else { return Ok(None) };
        if !session_ok && !rules.break_renew_in_place_ignores_session {
            return Ok(None);
        }
        if self.session_ended(o.sid).is_some() && now - o.proved > REPROOF {
            return Err(v(
                2,
                format!(
                    "renewed in place a pass of ended session {} at {now} with proved {}, past the re-proof limit",
                    o.sid, o.proved
                ),
            ));
        }
        let sh = &self.shells[c as usize];
        let n = Pass {
            level,
            generation: sh.generation,
            issued: now,
            seq: sh.seq,
            ..o
        };
        if !session_ok || admitted.is_none_or(|a| a < level) {
            self.log.bad_renewals.insert(n);
        }
        Ok(Some(n))
    }

    /// The link pass's rule at a shell: issued on the link alone.
    fn issue_link(&mut self, c: u8, b: u8, state: u32, out: &mut Vec<Msg>) {
        let sh = &self.shells[c as usize];
        if !sh.link || sh.down {
            return;
        }
        let pass = Pass {
            cid: c,
            pid: LINK,
            sid: LINK,
            level: Level::View,
            generation: sh.generation,
            proved: self.now,
            expires: Time::MAX,
            link: true,
            issued: self.now,
            seq: sh.seq,
            to: b,
        };
        self.hold(c, b, pass, state, out);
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

    /// A re-proof, as rule 11 starts one: a ticket and a pass by way of the
    /// instance, or a new link pass for a browser with no session.
    fn reprove(&mut self, b: u8, c: u8) -> Result<(), Violation> {
        if self.browsers[b as usize].sid.is_some() {
            self.apply(&Action::GetTicket { b })?;
            self.settle()?;
            self.apply(&Action::AskPass {
                b,
                c,
                ticket: true,
                old: true,
            })?;
        } else {
            self.apply(&Action::AskLinkPass { b, c })?;
        }
        self.settle()
    }

    /// Check 8, once faults stop: a browser the record admits (a live
    /// session admitted, or no session while the link is on) loads a page
    /// and is served, after at most one re-proof. A framed page re-proves
    /// first if its pass is past the re-proof limit, as its shell page
    /// would have before it.
    fn page_load_after_faults(&mut self, b: u8, c: u8) -> Result<(), Violation> {
        let br = &self.browsers[b as usize];
        let admitted = match br.sid {
            Some(sid) => self.truly_admitted(c, sid).is_some(),
            None => self.shells[c as usize].link && self.maker_up(c),
        };
        if !admitted {
            return Ok(());
        }
        if br.framed {
            self.background_after_faults(b, c)?;
        }
        let mut reproved = false;
        let mut waited = false;
        loop {
            let latest = self.pick(b, c, Pick::Latest);
            let mut out = Vec::new();
            let r = self.load(c, b, latest, &mut out)?;
            self.flush(out);
            match r {
                Loaded::Served => return Ok(()),
                Loaded::Pending if !waited => {
                    waited = true;
                    self.settle()?;
                }
                // A tab of its own is redirected; a framed page's shell page
                // re-proves when a request is refused.
                Loaded::Redirect if !reproved => {
                    reproved = true;
                    self.reprove(b, c)?;
                }
                Loaded::Refused if !reproved && self.browsers[b as usize].framed => {
                    reproved = true;
                    self.reprove(b, c)?;
                }
                _ => {
                    return Err(v(
                        8,
                        format!(
                            "browser {b}{}, admitted to clax {c}, loads a page with {latest:?} and is left {}",
                            if self.browsers[b as usize].framed {
                                " (framed)"
                            } else {
                                ""
                            },
                            match r {
                                Loaded::Refused => "refused",
                                Loaded::Pending => "waiting",
                                _ => "redirected again",
                            }
                        ),
                    ));
                }
            }
        }
    }

    /// Rule 11, once faults stop: a framed page's shell runs its next
    /// background hand-off (its 50 minutes come at the latest then).
    fn background_after_faults(&mut self, b: u8, c: u8) -> Result<(), Violation> {
        let br = &mut self.browsers[b as usize];
        if !br.framed || br.sid.is_none() {
            return Ok(());
        }
        br.background_at = self.now.saturating_sub(BACKGROUND);
        self.apply(&Action::Background { b, c, lost: false })?;
        self.settle()
    }

    /// Check 22, once faults stop: a framed page admitted to clax `c` whose
    /// socket there closed to connect again (1013, 4401 `reproof`), or
    /// whose room its script ended, has a socket that lives by a pass after
    /// its shell's next hand-off.
    fn room_after_faults(&mut self, b: u8, c: u8) -> Result<(), Violation> {
        let br = &self.browsers[b as usize];
        let closed = br.reconnect.contains_key(&c) || br.room_ended.contains(&c);
        let admitted = br
            .sid
            .is_some_and(|sid| self.truly_admitted(c, sid).is_some());
        if !br.framed || !closed || !admitted {
            return Ok(());
        }
        self.background_after_faults(b, c)?;
        for _ in 0..3 {
            if !self.browsers[b as usize].reconnect.contains_key(&c) {
                break;
            }
            self.apply(&Action::Reconnect { b, c })?;
            self.settle()?;
        }
        if !self.apps[c as usize].sockets.iter().any(|(sb, _)| *sb == b) {
            return Err(v(
                22,
                format!(
                    "browser {b} (framed), admitted to clax {c}, has no socket once faults stop{}",
                    if self.browsers[b as usize].room_ended.contains(&c) {
                        ": its room script ended the room"
                    } else {
                        ""
                    }
                ),
            ));
        }
        Ok(())
    }

    /// Check 12, once faults stop: a browser the record admits whose
    /// newest pass is proved within the re-proof limit, and before its
    /// session's expiry, has a request that is not a page load served, by
    /// its pass or by its renewal in place, with no re-proof.
    fn request_after_faults(&mut self, b: u8, c: u8) -> Result<(), Violation> {
        let br = &self.browsers[b as usize];
        let admitted = match br.sid {
            Some(sid) => self.truly_admitted(c, sid).is_some(),
            None => self.shells[c as usize].link && self.maker_up(c),
        };
        let Some(p) = self.pick(b, c, Pick::Latest) else {
            return Ok(());
        };
        if !admitted || self.now - p.proved > REPROOF || (!p.link && self.now >= p.expires) {
            return Ok(());
        }
        let edit = match br.sid {
            Some(sid) => self.truly_admitted(c, sid) == Some(Level::Edit),
            None => false,
        };
        for write in [false, true].into_iter().filter(|w| !w || edit) {
            if self.credit_after_faults(b, c, write)? != Credit::Pass {
                return Err(v(
                    12,
                    format!(
                        "browser {b}, admitted to clax {c}{} with {p:?} proved within the re-proof limit, has a {} not served by its pass",
                        if write { " at Edit" } else { "" },
                        if write { "write" } else { "request" }
                    ),
                ));
            }
        }
        Ok(())
    }

    /// A request with browser `b`'s newest pass once faults stop: whom it
    /// is served as, after its renewal in place if one is asked.
    fn credit_after_faults(&mut self, b: u8, c: u8, write: bool) -> Result<Credit, Violation> {
        let pass = self.pick(b, c, Pick::Latest);
        self.credit_of(b, c, pass, write)
    }

    /// A request with `pass` once faults stop: served by it, by the pass
    /// its renewal in place hands browser `b`, or, if that renewal is
    /// refused, as rule 2 serves a refused pass.
    fn credit_of(
        &mut self,
        b: u8,
        c: u8,
        pass: Option<Pass>,
        write: bool,
    ) -> Result<Credit, Violation> {
        let mut out = Vec::new();
        let credit = self.serve_credit(c, b, pass, write, &mut out)?;
        self.flush(out);
        let (Credit::Waiting, Some(p)) = (credit, pass) else {
            return Ok(credit);
        };
        self.settle()?;
        let renewed = self.pick(b, c, Pick::Latest).filter(|n| *n != p);
        match renewed {
            Some(n) if self.decide(c, Some(&n), write) == Some(true) => {
                self.check_served(c, Some(&n))?;
                Ok(Credit::Pass)
            }
            _ => self.as_visitor(c, &p, write),
        }
    }

    /// Check 17 and invariant 5, once faults stop, for a pass of someone
    /// the record does not admit: never served by the pass; while the site
    /// is open, served as an anonymous visitor's.
    fn unadmitted_after_faults(&mut self, b: u8, c: u8, p: Pass) -> Result<(), Violation> {
        let credit = self.credit_of(b, c, Some(p), false)?;
        if credit == Credit::Pass {
            return Err(v(
                5,
                format!(
                    "browser {b}, which the record does not admit to clax {c}, is served with {p:?}"
                ),
            ));
        }
        let open = self.shells[c as usize].open && self.maker_up(c);
        if open && credit != Credit::Visitor {
            return Err(v(
                17,
                format!(
                    "browser {b}, which the record does not admit to clax {c}, open to the world, is refused with {p:?}"
                ),
            ));
        }
        if !open && credit != Credit::Refused {
            return Err(v(
                5,
                format!("browser {b} is {credit:?} at clax {c}, closed, with {p:?}"),
            ));
        }
        Ok(())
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
        for c in 0..self.apps.len() as u8 {
            let app = &self.apps[c as usize];
            if let Some(g) = app.generation
                && let Some((b, p)) = app.sockets.iter().find(|(_, p)| p.generation < g)
            {
                return Err(v(
                    15,
                    format!(
                        "browser {b}'s socket at clax {c} still waits for the renewal of {p:?} once faults stop"
                    ),
                ));
            }
        }
        for c in (0..self.shells.len() as u8).filter(|_| self.replica) {
            let mut record = self.shells[c as usize].row();
            let mut replica = self.instance.replica[c as usize].clone();
            (record.generation, record.version) = (0, 0);
            (replica.generation, replica.version) = (0, 0);
            if record != replica {
                return Err(v(
                    14,
                    format!(
                        "clax {c}'s replica holds {replica:?} once faults stop, its record {record:?}"
                    ),
                ));
            }
        }
        for b in 0..self.browsers.len() as u8 {
            for c in 0..self.shells.len() as u8 {
                self.room_after_faults(b, c)?;
                self.request_after_faults(b, c)?;
                self.page_load_after_faults(b, c)?;
                if self.browsers[b as usize].sid.is_none()
                    && !(self.shells[c as usize].link && self.maker_up(c))
                {
                    let held: Vec<Pass> = self.browsers[b as usize]
                        .passes
                        .iter()
                        .filter(|p| p.cid == c && p.link)
                        .copied()
                        .collect();
                    for p in held {
                        self.unadmitted_after_faults(b, c, p)?;
                    }
                }
                let Some(sid) = self.browsers[b as usize].sid else {
                    let mut out = Vec::new();
                    let served = self.serve(c, b, None, false, &mut out)?;
                    self.flush(out);
                    let open = self.shells[c as usize].open && self.maker_up(c);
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
                        let latest = self.pick(b, c, Pick::Latest);
                        let read = latest.is_some()
                            && self.credit_after_faults(b, c, false)? == Credit::Pass;
                        let write = latest.is_some()
                            && self.credit_after_faults(b, c, true)? == Credit::Pass;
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
                            self.unadmitted_after_faults(b, c, p)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
