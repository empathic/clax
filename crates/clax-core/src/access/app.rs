//! A clax's app object, the one that serves its site: what it keeps about
//! access and how it decides requests and sockets (the access design of
//! 2026-12-17, rules 2, 3, 7, 10, 11 and 12). No I/O: the caller passes the
//! clock and a nonce, keeps [`StoredFacts`] by applying each [`Write`], sends
//! what each [`Step`] says, and keeps a [`SocketAttachment`] on each socket.
//!
//! - **Storage** ([`StoredFacts`]): the largest generation it has kept, with
//!   the open-to-the-world fact and the shell object's public key that came
//!   with it, and the sessions that ended within the hard limit. No access
//!   list.
//! - **Memory** ([`AppObject`]): the nonce of its question for the
//!   generation and the renewals it has asked for. Losing it (a crash,
//!   hibernation) loses nothing that matters: the asks are made again.
//! - **On each socket** ([`SocketAttachment`]): the pass it lives by, or
//!   none for an anonymous visitor's. A socket whose pass carries a smaller
//!   generation than the stored one is held, neither sent to nor read from,
//!   until its renewal is answered; that is read from the attachment and
//!   storage, never from memory.
//!
//! Every request served and every live socket says on whose authority
//! ([`Authority`]): a verified pass's claims, or an anonymous visitor's on a
//! site open to the world. While the site is open, a pass refused for any
//! reason, after any renewal, leaves its holder a visitor (rule 2).
//!
//! A [`Step`]'s writes are kept in storage before anything it sends goes
//! out, and before its socket actions are carried out (rule 3: kept before
//! answered).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::messages::{EndedSession, Generation, Renewed, ToApp, ToShell};
use super::{
    AppFacts, HARD_LIMIT_S, Holder, NotServed, PassClaims, REPROOF_S, Refused, serve, verify_pass,
};
use crate::db::Level;

/// How long, in seconds, the app object waits for an answer to a question
/// (the generation, or a renewal) before it asks again.
pub const ASK_AGAIN_S: i64 = 5;
/// How long, in seconds, it goes on asking to renew a pass for requests
/// alone before it gives up: the requests waiting on it have been answered
/// by then. A held socket's renewal is asked for as long as the socket is.
pub const GIVE_UP_S: i64 = 60;
/// How long, in seconds, after a renewal of a pass is answered the app
/// object waits before it asks again to renew that pass for a request that
/// needs a higher level than it carries (rule 11).
pub const LEVEL_ASK_AGAIN_S: i64 = 30;
/// The most passes it remembers asking to raise; the oldest is forgotten
/// first.
pub const MAX_LEVEL_ASKS: usize = 256;

/// What the app object keeps in storage.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StoredFacts {
    /// The largest generation it has kept; `None` while it has none (new,
    /// or its storage erased), when it serves nothing.
    pub current: Option<Generation>,
    /// Sessions that ended, each with when the shell object learned it,
    /// kept until more than [`HARD_LIMIT_S`] has passed since.
    pub ended: BTreeMap<String, i64>,
}

/// One change to [`StoredFacts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Write {
    /// A larger generation, replacing the one held.
    Current(Generation),
    /// A session ended.
    Ended(EndedSession),
    /// An ended session past the hard limit, no longer kept.
    Forget { session: String },
}

impl StoredFacts {
    /// `write` applied.
    pub fn apply(&mut self, write: &Write) {
        match write {
            Write::Current(g) => self.current = Some(g.clone()),
            Write::Ended(e) => {
                self.ended.insert(e.session.clone(), e.learned_at);
            }
            Write::Forget { session } => {
                self.ended.remove(session);
            }
        }
    }
}

/// Rule 7: whether a session the shell object learned ended at
/// `learned_at` is still kept at `now`.
fn keeps_ended(now: i64, learned_at: i64) -> bool {
    now.saturating_sub(learned_at) <= HARD_LIMIT_S
}

/// A request to the site.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The pass it carries, as the browser sent it.
    pub pass: Option<&'a str>,
    /// The lowest level that may make it: [`Level::Public`] for a read an
    /// anonymous visitor may make on a site open to the world.
    pub needs: Level,
    /// A page load in a tab, which a re-proof can redirect (rule 11).
    pub page_load: bool,
}

/// On whose authority a request is served or a socket lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Authority {
    /// A verified pass's: its person (or the link) and its level.
    Pass(PassClaims),
    /// An anonymous visitor's, on a site open to the world: nothing of any
    /// pass the request carried.
    Visitor,
}

/// What the app object does with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Serve(Authority),
    /// Serve it with the renewed pass's authority, and hand the browser the
    /// pass (rule 11).
    ServeRenewed {
        pass: String,
        claims: PassClaims,
    },
    Refuse(Refusal),
    /// A page load that needs a re-proof: redirect it by way of the
    /// instance's origin, as a first visit is (rule 11).
    Redirect,
    /// Hold the request until the renewal with this key is answered
    /// ([`Step::renewed`]), then decide it by [`AppObject::decide_renewed`].
    Wait(RenewalKey),
}

/// Why a request is refused or a socket closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// It has no generation in storage yet; it has asked for one, and a
    /// request made again shortly may be served.
    #[error("the site has no generation yet")]
    NoGeneration,
    /// No pass, and the site is not open to the world (or the request
    /// needs more than an anonymous visitor's level).
    #[error("the site is not open to the world")]
    NotOpen,
    #[error(transparent)]
    Invalid(Refused),
    #[error(transparent)]
    NotServed(NotServed),
    /// The pass's level is below what the request needs, and a renewal
    /// gave none higher.
    #[error("the pass's level is too low")]
    Level,
    /// The shell object refused to renew the pass (rule 5).
    #[error("the pass's renewal was refused")]
    RenewalRefused,
}

/// One ask to renew a pass in place: the pass, as the browser sent it, and
/// the generation the app object held when it asked.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenewalKey {
    pub pass: String,
    pub generation: u64,
}

impl Renewed {
    /// The ask this answers.
    pub fn key(&self) -> RenewalKey {
        RenewalKey {
            pass: self.pass.clone(),
            generation: self.generation,
        }
    }
}

/// What lives on a socket: the pass it lives by (none for an anonymous
/// visitor's), and the level it was opened for. Kept with the socket, so
/// that it outlives the object's memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketAttachment {
    pub pass: Option<String>,
    pub needs: Level,
}

/// Whether a socket goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketState {
    /// Send to it and read from it, on this authority.
    Live(Authority),
    /// Neither send to it nor read from it until its pass's renewal (or,
    /// with no generation in storage, the generation) is answered (rule
    /// 10).
    Held,
    /// Close it. A socket whose pass is refused closes even on an open
    /// site; the page reconnects as whoever it can.
    Close(Refusal),
}

/// What to do to a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketAction<S> {
    Close {
        socket: S,
        why: Refusal,
    },
    /// It lives by a renewed pass now: replace its attachment.
    Replace {
        socket: S,
        attachment: SocketAttachment,
    },
}

/// What the app object does after it takes a message or its alarm rings:
/// keep `writes`, then send `send` to its shell object and carry out
/// `sockets`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Step<S> {
    pub writes: Vec<Write>,
    pub send: Vec<ToShell>,
    pub sockets: Vec<SocketAction<S>>,
    /// A renewal answered: decide each request waiting on its
    /// [`Renewed::key`] by [`AppObject::decide_renewed`].
    pub renewed: Option<Renewed>,
}

impl<S> Default for Step<S> {
    fn default() -> Self {
        Step {
            writes: Vec::new(),
            send: Vec::new(),
            sockets: Vec::new(),
            renewed: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Asked {
    first: i64,
    last: i64,
}

/// A pass judged against the facts, page loads aside.
enum Judged {
    Serve(PassClaims),
    /// Refused only for a smaller generation.
    Stale(PassClaims),
    /// Of the current generation, refused only for its level.
    Low(PassClaims),
    No(Refusal),
}

/// Rule 11: a page load with this pass needs a ticket.
fn reproof_due(pass: &PassClaims, now: i64) -> bool {
    now.saturating_sub(pass.proved) > REPROOF_S
        || matches!(&pass.holder, Holder::Session(s) if now >= s.session_expires)
}

/// Rule 12: `new` is of the same holder as `old` and no older. Passes carry
/// no issue time, so age is read from what the shell object only raises: a
/// larger generation is newer, and at one generation a pass of a later
/// `proved` and no lower level (a lowering raises the generation) is no
/// older.
fn newer_of_same_holder(old: &PassClaims, new: &PassClaims) -> bool {
    let same = match (&old.holder, &new.holder) {
        (Holder::Session(a), Holder::Session(b)) => a.session == b.session,
        (Holder::Link, Holder::Link) => true,
        _ => false,
    };
    same && (new.generation > old.generation
        || (new.generation == old.generation && new.proved >= old.proved && new.level >= old.level))
}

/// A clax's app object: its stored facts and its memory.
#[derive(Debug, Clone)]
pub struct AppObject {
    clax: String,
    facts: StoredFacts,
    /// `facts.ended`'s keys, for [`serve`].
    ended: HashSet<String>,
    /// The nonce of its question for the generation, fresh at each wake.
    nonce: u64,
    asked_generation: Option<i64>,
    asked: HashMap<RenewalKey, Asked>,
    /// Passes whose renewal was answered, and when: a pass too low for a
    /// request is not asked to be raised again within [`LEVEL_ASK_AGAIN_S`].
    raised: HashMap<String, i64>,
}

impl AppObject {
    /// The app object of `clax`, waking with `facts` from storage (default
    /// if there are none) and a random `nonce` for its question.
    pub fn wake(clax: impl Into<String>, facts: StoredFacts, nonce: u64) -> AppObject {
        AppObject {
            clax: clax.into(),
            ended: facts.ended.keys().cloned().collect(),
            facts,
            nonce,
            asked_generation: None,
            asked: HashMap::new(),
            raised: HashMap::new(),
        }
    }

    /// What it keeps in storage, every write applied.
    pub fn facts(&self) -> &StoredFacts {
        &self.facts
    }

    fn generation(&self) -> Option<u64> {
        self.facts.current.as_ref().map(|g| g.generation)
    }

    /// Whether an anonymous visitor may make `req`.
    fn visitor_may(&self, req: &Request<'_>) -> bool {
        self.facts.current.as_ref().is_some_and(|g| g.open) && req.needs <= Level::Public
    }

    /// Rule 2: a refusal on an open site is a visitor's request.
    fn or_visitor(
        &self,
        d: (Decision, Vec<ToShell>),
        req: &Request<'_>,
    ) -> (Decision, Vec<ToShell>) {
        match d {
            (Decision::Refuse(_), send) if self.visitor_may(req) => {
                (Decision::Serve(Authority::Visitor), send)
            }
            other => other,
        }
    }

    /// Rule 4's acknowledgement of the largest generation held. Called
    /// only with one held.
    fn kept(&self) -> ToShell {
        ToShell::GenerationKept {
            generation: self.generation().unwrap_or_default(),
        }
    }

    fn write<S>(&mut self, write: Write, step: &mut Step<S>) {
        match &write {
            Write::Ended(e) => {
                self.ended.insert(e.session.clone());
            }
            Write::Forget { session } => {
                self.ended.remove(session);
            }
            Write::Current(g) => {
                let g = g.generation;
                self.asked.retain(|k, _| k.generation >= g);
            }
        }
        self.facts.apply(&write);
        step.writes.push(write);
    }

    /// Rule 3's question, unless asked within [`ASK_AGAIN_S`].
    fn ask_generation(&mut self, now: i64) -> Option<ToShell> {
        if self
            .asked_generation
            .is_some_and(|t| now.saturating_sub(t) < ASK_AGAIN_S)
        {
            return None;
        }
        self.asked_generation = Some(now);
        Some(ToShell::AskGeneration { nonce: self.nonce })
    }

    /// Rule 11's ask, one at a time for a pass and generation: made again
    /// once [`ASK_AGAIN_S`] has passed with no answer.
    fn ask_renewal(&mut self, key: &RenewalKey, now: i64) -> Option<ToShell> {
        match self.asked.get_mut(key) {
            Some(a) if now.saturating_sub(a.last) < ASK_AGAIN_S => return None,
            Some(a) => a.last = now,
            None => {
                self.asked.insert(
                    key.clone(),
                    Asked {
                        first: now,
                        last: now,
                    },
                );
            }
        }
        Some(ToShell::Renew {
            pass: key.pass.clone(),
            generation: key.generation,
        })
    }

    /// Remembers that `pass`'s renewal was answered at `now`, within
    /// [`MAX_LEVEL_ASKS`].
    fn answered(&mut self, pass: &str, now: i64) {
        self.raised
            .retain(|_, at| now.saturating_sub(*at) < LEVEL_ASK_AGAIN_S);
        if self.raised.len() >= MAX_LEVEL_ASKS
            && let Some(oldest) = self
                .raised
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(p, _)| p.clone())
        {
            self.raised.remove(&oldest);
        }
        self.raised.insert(pass.to_owned(), now);
    }

    /// Rule 2 for a pass at generation `current`.
    fn judge(&self, current: &Generation, raw: &str, needs: Level, now: i64) -> Judged {
        let key = current.shell_key.verifying_key();
        let pass = match verify_pass(raw, &[key], &self.clax, now) {
            Ok(p) => p,
            Err(e) => return Judged::No(Refusal::Invalid(e)),
        };
        // Everything but the generation: as if the pass's were current.
        let facts = AppFacts {
            generation: Some(0),
            ended_sessions: &self.ended,
        };
        if let Err(e) = serve(&pass, &facts, now) {
            return Judged::No(Refusal::NotServed(e));
        }
        let pass = pass.into_claims();
        if pass.generation < current.generation {
            Judged::Stale(pass)
        } else if pass.level < needs {
            Judged::Low(pass)
        } else {
            Judged::Serve(pass)
        }
    }

    /// Rule 3: with no generation it serves nothing, and asks for one.
    fn no_generation(&mut self, now: i64) -> (Decision, Vec<ToShell>) {
        let ask = self.ask_generation(now);
        let refuse = Decision::Refuse(Refusal::NoGeneration);
        (refuse, ask.into_iter().collect())
    }

    /// A request with `raw`, before rule 2's fall back to a visitor's
    /// access. A pass that is itself a renewal's answer is not renewed
    /// again for its level.
    fn by_pass(
        &mut self,
        raw: &str,
        req: &Request<'_>,
        renewed: bool,
        now: i64,
    ) -> (Decision, Vec<ToShell>) {
        let Some(current) = self.facts.current.clone() else {
            return self.no_generation(now);
        };
        let judged = self.judge(&current, raw, req.needs, now);
        if req.page_load {
            match &judged {
                // On an open site, a visitor's page rather than a sign-in.
                Judged::No(Refusal::Invalid(_) | Refusal::NotServed(_))
                    if !self.visitor_may(req) =>
                {
                    return (Decision::Redirect, Vec::new());
                }
                Judged::Serve(p) | Judged::Stale(p) | Judged::Low(p) if reproof_due(p, now) => {
                    return (Decision::Redirect, Vec::new());
                }
                _ => {}
            }
        }
        let ask = match judged {
            Judged::Serve(p) => return (Decision::Serve(Authority::Pass(p)), Vec::new()),
            Judged::No(r) => return (Decision::Refuse(r), Vec::new()),
            Judged::Low(_)
                if renewed
                    || self
                        .raised
                        .get(raw)
                        .is_some_and(|at| now.saturating_sub(*at) < LEVEL_ASK_AGAIN_S) =>
            {
                return (Decision::Refuse(Refusal::Level), Vec::new());
            }
            Judged::Low(_) | Judged::Stale(_) => RenewalKey {
                pass: raw.to_owned(),
                generation: current.generation,
            },
        };
        let send = self.ask_renewal(&ask, now);
        (Decision::Wait(ask), send.into_iter().collect())
    }

    /// Rules 2 and 11: what to do with `req` at `now`, and what to send the
    /// shell object.
    ///
    /// A pass refused only for its generation, or of the current generation
    /// but too low for the request, is renewed in place: the request waits.
    /// While the site is open, a request whose pass is otherwise refused is
    /// an anonymous visitor's, served as one when that is enough. A page
    /// load past the re-proof limit or its session's expiry is redirected
    /// for a re-proof; so is one, on a site not open to the world, with no
    /// pass, or whose pass does not verify or whose session ended.
    pub fn decide(&mut self, req: &Request<'_>, now: i64) -> (Decision, Vec<ToShell>) {
        if self.facts.current.is_none() {
            return self.no_generation(now);
        }
        let Some(raw) = req.pass else {
            let d = if self.visitor_may(req) {
                Decision::Serve(Authority::Visitor)
            } else if req.page_load {
                Decision::Redirect
            } else {
                Decision::Refuse(Refusal::NotOpen)
            };
            return (d, Vec::new());
        };
        let d = self.by_pass(raw, req, false, now);
        self.or_visitor(d, req)
    }

    /// Rule 11: a request that waited on the renewal `r` answers, decided
    /// against the generation held now. A renewed pass that is stale again
    /// (a second change came in between) waits again; one still too low for
    /// the request is refused. A refusal asked at an older generation than
    /// the one held decides the request again from its own pass. On an open
    /// site, a refused renewal leaves a visitor's request.
    pub fn decide_renewed(
        &mut self,
        r: &Renewed,
        req: &Request<'_>,
        now: i64,
    ) -> (Decision, Vec<ToShell>) {
        let Some(held) = self.generation() else {
            return self.no_generation(now);
        };
        let d = match &r.renewed {
            None if r.generation < held => {
                let again = Request {
                    pass: Some(&r.pass),
                    ..*req
                };
                return self.decide(&again, now);
            }
            None => (Decision::Refuse(Refusal::RenewalRefused), Vec::new()),
            Some(pass) => match self.by_pass(pass, req, true, now) {
                (Decision::Serve(Authority::Pass(claims)), send) => (
                    Decision::ServeRenewed {
                        pass: pass.clone(),
                        claims,
                    },
                    send,
                ),
                other => other,
            },
        };
        self.or_visitor(d, req)
    }

    /// Rule 10: whether a socket goes on at `now`, and what to send: a held
    /// socket's renewal is asked for (again) here, so a frame arriving after
    /// a wake with memory gone asks.
    pub fn socket(&mut self, att: &SocketAttachment, now: i64) -> (SocketState, Vec<ToShell>) {
        let Some(current) = self.facts.current.clone() else {
            let ask = self.ask_generation(now);
            return (SocketState::Held, ask.into_iter().collect());
        };
        let Some(pass) = &att.pass else {
            let open = current.open && att.needs <= Level::Public;
            let state = if open {
                SocketState::Live(Authority::Visitor)
            } else {
                SocketState::Close(Refusal::NotOpen)
            };
            return (state, Vec::new());
        };
        match self.judge(&current, pass, att.needs, now) {
            Judged::Serve(p) => (SocketState::Live(Authority::Pass(p)), Vec::new()),
            Judged::Low(_) => (SocketState::Close(Refusal::Level), Vec::new()),
            Judged::No(r) => (SocketState::Close(r), Vec::new()),
            Judged::Stale(_) => {
                let key = RenewalKey {
                    pass: pass.clone(),
                    generation: current.generation,
                };
                let ask = self.ask_renewal(&key, now);
                (SocketState::Held, ask.into_iter().collect())
            }
        }
    }

    /// Rule 10: why a socket living by `att` may carry nothing more at `now`
    /// by the time alone: its pass's session expired, or the pass passed
    /// the hard limit. Each message a socket carries is judged by this, so
    /// an alarm that rings late lets nothing through; anything else (an
    /// older generation, an ended session) is its check's to find.
    pub fn socket_lapsed(&self, att: &SocketAttachment, now: i64) -> Option<Refusal> {
        let current = self.facts.current.as_ref()?;
        match self.judge(current, att.pass.as_deref()?, att.needs, now) {
            Judged::No(
                r @ Refusal::NotServed(NotServed::SessionExpired | NotServed::ProvedTooLongAgo),
            ) => Some(r),
            _ => None,
        }
    }

    /// Rule 12: the attachment a socket lives by once the browser presents
    /// `new`, if it takes it: a pass of the same session (or a link pass
    /// for a link pass), no older, and served now. A visitor's socket takes
    /// none; the page reconnects with its pass.
    pub fn socket_newer_pass(
        &self,
        att: &SocketAttachment,
        new: &str,
        now: i64,
    ) -> Option<SocketAttachment> {
        let current = self.facts.current.as_ref()?;
        let held = att.pass.as_deref()?;
        let Judged::Serve(n) = self.judge(current, new, att.needs, now) else {
            return None;
        };
        let key = current.shell_key.verifying_key();
        let old = verify_pass(held, &[key], &self.clax, now).ok()?;
        newer_of_same_holder(old.claims(), &n).then(|| SocketAttachment {
            pass: Some(new.to_owned()),
            needs: att.needs,
        })
    }

    /// Every socket's state after the facts changed: refused ones close,
    /// held ones ask.
    fn sweep<S: Clone>(&mut self, sockets: &[(S, SocketAttachment)], now: i64, step: &mut Step<S>) {
        for (socket, att) in sockets {
            let (state, send) = self.socket(att, now);
            step.send.extend(send);
            if let SocketState::Close(why) = state {
                step.sockets.push(SocketAction::Close {
                    socket: socket.clone(),
                    why,
                });
            }
        }
    }

    /// Takes `msg` from the shell object at `now`, with the sockets open.
    pub fn take<S: Clone>(
        &mut self,
        msg: ToApp,
        sockets: &[(S, SocketAttachment)],
        now: i64,
    ) -> Step<S> {
        let mut step = Step::default();
        match msg {
            // Rules 3 and 4: only a larger generation is taken, and the
            // largest held is acknowledged once kept.
            ToApp::Generation(g) => match self.generation() {
                // With none in storage, only the answer to its own question.
                None => step.send.extend(self.ask_generation(now)),
                Some(held) => {
                    if g.generation > held {
                        self.write(Write::Current(g), &mut step);
                    }
                    step.send.push(self.kept());
                }
            },
            ToApp::GenerationAnswer(a) => {
                let take = match self.generation() {
                    None => a.nonce == self.nonce,
                    Some(held) => a.current.generation > held,
                };
                if take {
                    for e in a.ended {
                        if keeps_ended(now, e.learned_at)
                            && !self.facts.ended.contains_key(&e.session)
                        {
                            self.write(Write::Ended(e), &mut step);
                        }
                    }
                    self.write(Write::Current(a.current), &mut step);
                    self.asked_generation = None;
                }
                if self.generation().is_some() {
                    step.send.push(self.kept());
                }
            }
            ToApp::SessionEnded(e) => {
                let session = e.session.clone();
                if keeps_ended(now, e.learned_at) && !self.facts.ended.contains_key(&session) {
                    self.write(Write::Ended(e), &mut step);
                }
                step.send.push(ToShell::SessionEndedKept { session });
            }
            ToApp::Renewed(r) => {
                self.asked.remove(&r.key());
                self.answered(&r.pass, now);
                if self.facts.current.is_some() {
                    self.renewed_sockets(&r, sockets, now, &mut step);
                }
                step.renewed = Some(r);
            }
        }
        if !step.writes.is_empty() {
            self.sweep(sockets, now, &mut step);
        }
        step
    }

    /// Rule 10 at a renewal's answer: each socket living by the asked pass
    /// goes on by the renewed one (held again if a second change came in
    /// between), or closes if it was refused. A refusal asked at an older
    /// generation than the one held is left to the socket's own ask at the
    /// current one.
    fn renewed_sockets<S: Clone>(
        &mut self,
        r: &Renewed,
        sockets: &[(S, SocketAttachment)],
        now: i64,
        step: &mut Step<S>,
    ) {
        let held = self.generation().unwrap_or_default();
        let of_pass = sockets
            .iter()
            .filter(|(_, a)| a.pass.as_deref() == Some(r.pass.as_str()));
        for (socket, att) in of_pass {
            let Some(new) = &r.renewed else {
                if r.generation >= held {
                    step.sockets.push(SocketAction::Close {
                        socket: socket.clone(),
                        why: Refusal::RenewalRefused,
                    });
                }
                continue;
            };
            let attachment = SocketAttachment {
                pass: Some(new.clone()),
                needs: att.needs,
            };
            let (state, send) = self.socket(&attachment, now);
            step.send.extend(send);
            step.sockets.push(match state {
                SocketState::Close(why) => SocketAction::Close {
                    socket: socket.clone(),
                    why,
                },
                SocketState::Live(_) | SocketState::Held => SocketAction::Replace {
                    socket: socket.clone(),
                    attachment,
                },
            });
        }
    }

    /// The alarm: forgets ended sessions past the hard limit, asks again
    /// what went unanswered, and closes the sockets it no longer serves
    /// (a session expired, the hard limit passed).
    pub fn alarm<S: Clone>(&mut self, sockets: &[(S, SocketAttachment)], now: i64) -> Step<S> {
        let mut step = Step::default();
        let past: Vec<String> = self
            .facts
            .ended
            .iter()
            .filter(|(_, at)| !keeps_ended(now, **at))
            .map(|(s, _)| s.clone())
            .collect();
        for session in past {
            self.write(Write::Forget { session }, &mut step);
        }
        match self.generation() {
            None => step.send.extend(self.ask_generation(now)),
            Some(g) => {
                self.asked
                    .retain(|_, a| now.saturating_sub(a.first) <= GIVE_UP_S);
                let due: Vec<RenewalKey> = self
                    .asked
                    .keys()
                    .filter(|k| k.generation == g)
                    .cloned()
                    .collect();
                for key in due {
                    step.send.extend(self.ask_renewal(&key, now));
                }
            }
        }
        self.sweep(sockets, now, &mut step);
        step
    }

    /// When the alarm should next ring, if at all: while it has no
    /// generation, while any socket is held or an ask is unanswered, when an
    /// ended session passes the hard limit, and when a socket's session
    /// expires or its pass passes the hard limit.
    pub fn next_alarm<S>(&self, sockets: &[(S, SocketAttachment)], now: i64) -> Option<i64> {
        let mut at: Option<i64> = None;
        let mut at_least = |t: i64| at = Some(at.map_or(t, |a| a.min(t)));
        for learned_at in self.facts.ended.values() {
            at_least(learned_at.saturating_add(HARD_LIMIT_S + 1));
        }
        let Some(current) = &self.facts.current else {
            at_least(self.asked_generation.map_or(now, |t| t + ASK_AGAIN_S));
            return at.map(|t| t.max(now));
        };
        for (key, a) in &self.asked {
            if key.generation == current.generation {
                at_least(a.last + ASK_AGAIN_S);
            }
        }
        for (_, att) in sockets {
            let Some(pass) = &att.pass else {
                // A visitor's closes with a generation that closes the site.
                if !(current.open && att.needs <= Level::Public) {
                    at_least(now);
                }
                continue;
            };
            match self.judge(current, pass, att.needs, now) {
                Judged::Serve(p) => {
                    at_least(p.proved.saturating_add(HARD_LIMIT_S + 1));
                    if let Holder::Session(s) = &p.holder {
                        at_least(s.session_expires);
                    }
                }
                Judged::Stale(_) => {
                    let key = RenewalKey {
                        pass: pass.clone(),
                        generation: current.generation,
                    };
                    at_least(self.asked.get(&key).map_or(now, |a| a.last + ASK_AGAIN_S));
                }
                Judged::Low(_) | Judged::No(_) => at_least(now),
            }
        }
        at.map(|t| t.max(now))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
#[path = "app_tests.rs"]
mod tests;
