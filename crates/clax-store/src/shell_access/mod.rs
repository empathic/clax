//! One clax's own access record and what its shell object keeps beside it
//! (the access design of 2026-12-17, "Access lives with the clax"), in a
//! store of its own: on the Worker a Durable Object's database
//! ([`ShellAccess::open_on`]), on a local daemon one SQLite file
//! ([`ShellAccess::open`]). Its schema has a migration list of its own.
//!
//! Every operation is one transaction. It takes the time (Unix seconds)
//! from its caller, and the store's one random value, the seed of the
//! clax's signing key, comes with the import. No operation does I/O: each
//! returns what its caller must send ([`Sends`]) or answer ([`Issued`]).
//!
//! - **Generation** (rules 1, 3 and 13). It rises, in the transaction that
//!   changes the record, when someone loses access or has it lowered: a
//!   share removed or lowered, the link turned off or lowered, a person
//!   removed, their rights narrowed or their display name lost. It rises too when the site opens or closes
//!   to the world and when the maker is taken down or reinstated, so the
//!   open-to-the-world fact travels with a generation. A session's end
//!   raises none (rule 7).
//! - **Record version.** It rises with every change of the record (shares,
//!   link, listed, open to the world, taken down) and every raise of the
//!   generation. The record goes to the instance ([`Replica`]) until the
//!   instance confirms its version ([`ShellAccess::instance_confirms`]).
//! - **Notices** (rules 7, 8 and 13) may arrive late, twice or out of
//!   order: a person's rights and a maker's takedown each keep their own
//!   revision and ignore one no larger, and a session's end is taken once.
//! - **Passes** (rules 5 and 6). A pass is issued or renewed only for
//!   someone the record admits ([`crate::access::read_level`]), never for
//!   a session told ended, and a session's first pass only once the
//!   instance recorded it ([`ShellAccess::first_pass_recorded`]).
//! - **Import.** [`ShellAccess::import`] writes the record from the
//!   instance's rows, again and again, until any other operation runs.

mod migrations;
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;

use crate::access::{Asker, ClaxAccess, Refusal, Share, read_level};
use crate::hosted::LinkAccess;
use crate::shares::ShareAccess;
use clax_core::access::messages;
use clax_core::access::{
    HARD_LIMIT_S, Holder, PassClaims, PersonRights, Refused, RenewRefused, SignedPass, SigningKey,
    TicketClaims, Verified, VerifyingKey, verify_pass, verify_ticket,
};
use clax_core::db::Level;
use clax_core::rights::Rights;
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

/// A clax's access record: what its shell object decides by, and what the
/// instance keeps a replica of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Its maker's public ID; `None` for the instance's owner.
    pub maker: Option<String>,
    /// Taken down with its maker (rule 13): it admits no one.
    pub taken_down: bool,
    /// Each person it is shared with, by public ID, in ID order.
    pub shares: Vec<(String, ShareAccess)>,
    /// What anyone with its link may do, when it is shared by link.
    pub link: Option<LinkAccess>,
    /// Its link is listed.
    pub listed: bool,
    /// Its site is open to the world.
    pub world: bool,
}

/// What the instance hands a clax's store when the clax moves to it.
#[derive(Clone, Debug)]
pub struct Import {
    /// The clax's ID.
    pub clax: String,
    /// The instance's owner's public ID: a ticket of theirs asks as the
    /// owner.
    pub owner: String,
    /// The instance is hosted ([`Asker::Owner`]).
    pub hosted: bool,
    pub record: Record,
    /// The revision of the newest maker notice the record reflects.
    pub takedown_revision: u64,
    /// The key the instance signs tickets with.
    pub instance_key: VerifyingKey,
}

/// The record as the instance's replica takes it: only a larger `version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replica {
    pub clax: String,
    pub version: u64,
    pub generation: u64,
    pub record: Record,
}

/// A generation for the app object (rule 3): the fact of being open to the
/// world it sets, and the key its passes verify by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToApp {
    pub generation: u64,
    pub open: bool,
    pub key: VerifyingKey,
}

/// A session the shell object was told ended (rule 7), and when it learned
/// it, Unix seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedSession {
    pub session: String,
    pub learned: i64,
}

/// The answer to an app object's question for the generation (rule 3):
/// the generation, and the sessions that ended within the hard limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAnswer {
    pub app: ToApp,
    pub ended: Vec<EndedSession>,
}

/// What an operation's caller must send. Each is sent again, by
/// [`ShellAccess::owed`] from the alarm, until it is confirmed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sends {
    /// A generation for the app object, until it confirms it
    /// ([`ShellAccess::app_confirms`]).
    pub app: Option<ToApp>,
    /// Sessions for the app object, until it confirms it took each.
    pub app_ended: Vec<EndedSession>,
    /// The record for the instance's replica, until it confirms its
    /// version ([`ShellAccess::instance_confirms`]).
    pub instance: Option<Replica>,
    /// Rule 4: the change took access away, and is answered as confirmed
    /// only once the app object confirmed this generation; else as kept and
    /// not yet confirmed by the site.
    pub confirm: Option<u64>,
}

/// The instance's answer to a request to record a session's first pass
/// here (rule 6), with the person's revision and rights (rule 8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub session: String,
    pub person: String,
    /// The instance recorded it; it refuses for an ended session.
    pub recorded: bool,
    pub rights: PersonRights,
}

/// Why no pass is issued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPass {
    /// The ticket does not verify, has expired, or its session expired.
    Ticket(Refused),
    /// The old pass does not verify for this clax.
    Pass(Refused),
    /// The ticket is of another session or person than the pass, or than
    /// the instance's answer.
    OtherSession,
    /// The shell object was told the session ended.
    SessionEnded,
    /// The pass's session expired.
    SessionExpired,
    /// A renewal without a ticket of a pass proved past the re-proof limit.
    NeedsTicket,
    /// A renewal without a ticket for a session the instance never
    /// recorded here.
    NotRecorded,
    /// The instance refused to record the session's first pass.
    InstanceRefused,
    /// The record does not admit the holder ([`read_level`]'s refusal).
    NotAdmitted(Refusal),
}

/// What a request for a pass gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    Pass(SignedPass),
    /// Rule 6: the caller asks the instance to record a first pass of
    /// `session` here, then hands its answer to
    /// [`ShellAccess::first_pass_recorded`].
    AskInstance {
        session: String,
        person: String,
    },
    Refused(NoPass),
}

/// A request's answer, and what its caller must send: a ticket that lowers
/// its person's rights raises the generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issued {
    pub answer: Issue,
    pub sends: Sends,
}

/// How long, in seconds, a pass waits for its code ([`ShellAccess::hold_pass`]).
pub const CODE_LIFE_S: i64 = 60;

/// One clax's access store, on one connection.
pub struct ShellAccess {
    conn: Connection,
}

/// The record row and its shares, as an operation reads and changes them.
struct State {
    clax: String,
    owner: String,
    hosted: bool,
    record: Record,
    takedown_revision: u64,
    generation: u64,
    version: u64,
    app_confirmed: u64,
    instance_confirmed: u64,
    seed: [u8; 32],
    raised: bool,
    bumped: bool,
}

impl State {
    fn load(c: &Connection) -> Result<Option<State>> {
        let row = c
            .query_row(
                "SELECT clax, owner, hosted, maker, taken_down, takedown_revision, link, listed,
                        world, generation, version, app_confirmed, instance_confirmed, seed
                   FROM record",
                [],
                |r| {
                    Ok(State {
                        clax: r.get(0)?,
                        owner: r.get(1)?,
                        hosted: r.get(2)?,
                        record: Record {
                            maker: r.get(3)?,
                            taken_down: r.get(4)?,
                            shares: Vec::new(),
                            link: r
                                .get::<_, Option<String>>(6)?
                                .as_deref()
                                .and_then(LinkAccess::parse),
                            listed: r.get(7)?,
                            world: r.get(8)?,
                        },
                        takedown_revision: r.get(5)?,
                        generation: r.get(9)?,
                        version: r.get(10)?,
                        app_confirmed: r.get(11)?,
                        instance_confirmed: r.get(12)?,
                        seed: r.get(13)?,
                        raised: false,
                        bumped: false,
                    })
                },
            )
            .optional()?;
        let Some(mut st) = row else { return Ok(None) };
        st.load_shares(c)?;
        Ok(Some(st))
    }

    fn load_shares(&mut self, c: &Connection) -> Result<()> {
        let mut q = c.prepare_cached("SELECT person, access FROM shares ORDER BY person")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        self.record.shares.clear();
        for row in rows {
            let (person, access) = row?;
            if let Some(access) = ShareAccess::parse(&access) {
                self.record.shares.push((person, access));
            }
        }
        Ok(())
    }

    fn save(&self, tx: &Transaction<'_>) -> Result<()> {
        let r = &self.record;
        tx.execute(
            "UPDATE record SET maker = ?1, taken_down = ?2, takedown_revision = ?3, link = ?4,
                    listed = ?5, world = ?6, generation = ?7, version = ?8,
                    app_confirmed = ?9, instance_confirmed = ?10",
            params![
                r.maker,
                r.taken_down,
                self.takedown_revision,
                r.link.map(LinkAccess::as_str),
                r.listed,
                r.world,
                self.generation,
                self.version,
                self.app_confirmed,
                self.instance_confirmed,
            ],
        )?;
        Ok(())
    }

    /// A change of the record: the version rises, once per operation.
    fn bump(&mut self) {
        if !self.bumped {
            self.version += 1;
            self.bumped = true;
        }
    }

    /// A change that raises the generation, once per operation, and with
    /// it the version.
    fn raise(&mut self) {
        if !self.raised {
            self.generation += 1;
            self.raised = true;
        }
        self.bump();
    }

    fn refused(&self, why: NoPass) -> Result<Issued> {
        Ok(self.issued(Issue::Refused(why)))
    }

    /// The record as [`read_level`] reads it.
    fn access(&self) -> ClaxAccess {
        ClaxAccess {
            id: self.clax.clone(),
            maker: self.record.maker.clone(),
            taken_down: self.record.taken_down,
            deleted: false,
            has_version: true,
            shares: (self.record.shares.iter())
                .map(|(p, a)| Share {
                    public_id: p.clone(),
                    owner: *p == self.owner,
                    access: *a,
                })
                .collect(),
            link: self.record.link,
            world: self.record.world,
        }
    }

    fn key(&self) -> SigningKey {
        SigningKey::from_seed(&self.seed)
    }

    fn to_app(&self) -> ToApp {
        ToApp {
            generation: self.generation,
            open: self.access().open_to_world(),
            key: self.key().verifying_key(),
        }
    }

    fn replica(&self) -> Replica {
        Replica {
            clax: self.clax.clone(),
            version: self.version,
            generation: self.generation,
            record: self.record.clone(),
        }
    }

    /// What this operation's changes owe so far; `takes_away` asks for
    /// rule 4's confirmation of the generation.
    fn sends(&self, takes_away: bool) -> Sends {
        Sends {
            app: self.raised.then(|| self.to_app()),
            app_ended: Vec::new(),
            instance: self.bumped.then(|| self.replica()),
            confirm: (takes_away && self.raised).then_some(self.generation),
        }
    }

    fn issued(&self, answer: Issue) -> Issued {
        Issued {
            answer,
            sends: self.sends(self.raised),
        }
    }

    fn sign(&self, claims: &PassClaims) -> Result<Issue> {
        self.key()
            .sign_pass(claims)
            .map(Issue::Pass)
            .map_err(|e| CoreError::invalid("invalid_claims", e.to_string()))
    }
}

/// The link's access in order: none, view, comment.
fn link_rank(link: Option<LinkAccess>) -> u8 {
    match link {
        None => 0,
        Some(LinkAccess::Viewer) => 1,
        Some(LinkAccess::Commenter) => 2,
    }
}

fn keep_key(tx: &Transaction<'_>, key: &VerifyingKey) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO instance_keys (key) VALUES (?1)",
        params![key.to_bytes().as_slice()],
    )?;
    Ok(())
}

fn instance_keys(c: &Connection) -> Result<Vec<VerifyingKey>> {
    let mut q = c.prepare_cached("SELECT key FROM instance_keys")?;
    let keys = q.query_map([], |r| r.get::<_, [u8; 32]>(0))?;
    Ok(keys
        .map(|k| k.map(VerifyingKey::from_bytes))
        .collect::<rusqlite::Result<_>>()?)
}

fn person_rights(c: &Connection, person: &str) -> Result<Option<PersonRights>> {
    let row: Option<(u64, Option<String>, bool)> = c
        .prepare_cached("SELECT revision, rights, named FROM persons WHERE person = ?1")?
        .query_row(params![person], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let Some((revision, rights, named)) = row else {
        return Ok(None);
    };
    let rights = match rights {
        None => None,
        Some(json) => {
            let v = serde_json::from_str(&json)
                .map_err(|e| CoreError::invalid("invalid_rights", e.to_string()))?;
            Some(Rights::parse_internal(&v)?)
        }
    };
    Ok(Some(PersonRights {
        revision,
        rights,
        named,
    }))
}

/// Whether `new` takes from a person something `held` gave: removal,
/// rights that no longer allow all they did, or the display name lost.
fn lowers(held: &PersonRights, new: &PersonRights) -> bool {
    let rights = match (&held.rights, &new.rights) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(h), Some(n)) => !h.is_narrower_or_equal(n),
    };
    rights || (held.named && !new.named)
}

/// Rule 8: takes what `new` says of `person` unless the revision held is
/// as large, raising the generation when it takes something from them
/// ([`lowers`]).
fn take_person(
    tx: &Transaction<'_>,
    st: &mut State,
    person: &str,
    new: &PersonRights,
) -> Result<()> {
    let held = person_rights(tx, person)?;
    if held.as_ref().is_some_and(|h| new.revision <= h.revision) {
        return Ok(());
    }
    let rights = new.rights.as_ref().map(|r| r.to_json().to_string());
    tx.execute(
        "INSERT INTO persons (person, revision, rights, named) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (person) DO UPDATE SET revision = ?2, rights = ?3, named = ?4",
        params![person, new.revision, rights, new.named],
    )?;
    if held.is_some_and(|h| lowers(&h, new)) {
        st.raise();
    }
    Ok(())
}

fn ended(c: &Connection, session: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT 1 FROM ended_sessions WHERE session = ?1")?
            .exists(params![session])?,
    )
}

fn recorded(c: &Connection, session: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT 1 FROM recorded_sessions WHERE session = ?1")?
            .exists(params![session])?,
    )
}

/// The level `person`'s browser holds at the clax's site, as the
/// instance's site callers have it (`clax_http::db_caller::site_caller_at`):
/// [`read_level`]'s, but `interact` is `view` for someone without a display
/// name. The owner asks as the owner; a person by their rights as set on
/// the instance, which apply within their reach. A removed person (rights
/// `None`, as the newest notice, ticket or rule 6 answer said) asks as a
/// guest: by the link's rights alone, at `public`, their shares kept for a
/// reinstatement. A person with no revision here is admitted at nothing:
/// every pass is first issued by a ticket or a rule 6 answer, which carry
/// the person's revision, rights and display name and are taken first.
fn admits(c: &Connection, st: &State, person: &str) -> Result<std::result::Result<Level, NoPass>> {
    let access = st.access();
    let held = person_rights(c, person)?;
    let named = held.as_ref().is_some_and(|h| h.named);
    let level = match &held {
        _ if person == st.owner => read_level(&access, Asker::Owner { hosted: st.hosted }),
        None => Err(Refusal::NotAdmitted),
        Some(PersonRights { rights: None, .. }) => read_level(&access, Asker::Guest),
        Some(PersonRights {
            rights: Some(rights),
            ..
        }) => read_level(
            &access,
            Asker::Person {
                public_id: person,
                rights,
            },
        ),
    };
    let level = level.map(|l| match l {
        Level::Interact if !named => Level::View,
        l => l,
    });
    Ok(level.map_err(NoPass::NotAdmitted))
}

/// Rules 5 and 6 for a verified ticket: a pass proved by it, once the
/// instance has recorded the session here.
fn by_ticket(c: &Connection, st: &State, t: &Verified<TicketClaims>) -> Result<Issue> {
    let claims = t.claims();
    if ended(c, &claims.session)? {
        return Ok(Issue::Refused(NoPass::SessionEnded));
    }
    let level = match admits(c, st, &claims.person)? {
        Ok(l) => l,
        Err(e) => return Ok(Issue::Refused(e)),
    };
    if !recorded(c, &claims.session)? {
        return Ok(Issue::AskInstance {
            session: claims.session.clone(),
            person: claims.person.clone(),
        });
    }
    st.sign(&PassClaims::proved_by(t, &st.clax, level, st.generation))
}

/// A link pass, proved now, while the record admits the link.
fn link_issue(st: &State, now: i64) -> Result<Issue> {
    match read_level(&st.access(), Asker::Link) {
        Err(r) => Ok(Issue::Refused(NoPass::NotAdmitted(r))),
        Ok(level) => st.sign(&PassClaims::link(&st.clax, level, st.generation, now)),
    }
}

impl ShellAccess {
    /// Opens (creating when missing, with its directory) the store at
    /// `path`, in WAL mode, and migrates it.
    ///
    /// # Errors
    /// The file system's and the database's.
    pub fn open(path: &std::path::Path) -> Result<ShellAccess> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        ShellAccess::open_on(crate::exec::open_writer(path)?)
    }

    /// The store on `conn`, one connection its host opened (a Durable
    /// Object's), migrated.
    ///
    /// # Errors
    /// The database's; [`CoreError::SchemaNewer`] for a store newer than
    /// this build.
    pub fn open_on(conn: Connection) -> Result<ShellAccess> {
        migrate(&conn)?;
        Ok(ShellAccess { conn })
    }

    fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Runs `f` on the record in one transaction, which fences the import
    /// and keeps what `f` changed.
    fn change<T>(&self, f: impl FnOnce(&Transaction<'_>, &mut State) -> Result<T>) -> Result<T> {
        self.with_tx(|tx| {
            let mut st = State::load(tx)?.ok_or(CoreError::NotFound)?;
            tx.execute("UPDATE record SET fenced = 1", [])?;
            let out = f(tx, &mut st)?;
            st.save(tx)?;
            Ok(out)
        })
    }

    /// Holds `pass` for a browser to fetch once with the code whose SHA-256
    /// (hex) is `hash`, beside site state `state`, until [`CODE_LIFE_S`]
    /// past `now`. Codes past their expiry are deleted with it.
    ///
    /// # Errors
    /// The database's.
    pub fn hold_pass(&self, hash: &str, pass: &str, state: &str, now: i64) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM pass_codes WHERE expires <= ?1", params![now])?;
            tx.execute(
                "INSERT INTO pass_codes (hash, pass, state, expires) VALUES (?1, ?2, ?3, ?4)",
                params![hash, pass, state, now + CODE_LIFE_S],
            )?;
            Ok(())
        })
    }

    /// The pass held under the code whose SHA-256 (hex) is `hash`, when it
    /// was bound to `state` and has not expired at `now`; the code is
    /// spent by the read, whatever it answers, and codes past their expiry
    /// are deleted with it.
    ///
    /// # Errors
    /// The database's.
    pub fn redeem_code(&self, hash: &str, state: &str, now: i64) -> Result<Option<String>> {
        self.with_tx(|tx| {
            tx.execute("DELETE FROM pass_codes WHERE expires <= ?1", params![now])?;
            let held: Option<(String, String)> = tx
                .query_row(
                    "DELETE FROM pass_codes WHERE hash = ?1 RETURNING pass, state",
                    params![hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(held.and_then(|(pass, s)| (s == state).then_some(pass)))
        })
    }

    /// Writes the record from `import`, the instance's rows, with `seed`
    /// for the clax's signing key when it has none yet: `false`, changing
    /// nothing, once any other operation has run. The first import starts
    /// the generation and the version at 1; a later one keeps both, and
    /// the key.
    ///
    /// # Errors
    /// The database's.
    pub fn import(&self, import: &Import, seed: [u8; 32]) -> Result<bool> {
        self.with_tx(|tx| {
            let fenced: Option<bool> = tx
                .query_row("SELECT fenced FROM record", [], |r| r.get(0))
                .optional()?;
            if fenced == Some(true) {
                return Ok(false);
            }
            let r = &import.record;
            tx.execute(
                "INSERT INTO record (one, clax, owner, hosted, maker, taken_down,
                        takedown_revision, link, listed, world, generation, version, seed)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, 1, ?10)
                 ON CONFLICT (one) DO UPDATE SET clax = ?1, owner = ?2, hosted = ?3,
                        maker = ?4, taken_down = ?5, takedown_revision = ?6, link = ?7,
                        listed = ?8, world = ?9",
                params![
                    import.clax,
                    import.owner,
                    import.hosted,
                    r.maker,
                    r.taken_down,
                    import.takedown_revision,
                    r.link.map(LinkAccess::as_str),
                    r.listed,
                    r.world,
                    seed.as_slice(),
                ],
            )?;
            tx.execute("DELETE FROM shares", [])?;
            for (person, access) in &r.shares {
                tx.execute(
                    "INSERT OR REPLACE INTO shares (person, access) VALUES (?1, ?2)",
                    params![person, access.as_str()],
                )?;
            }
            keep_key(tx, &import.instance_key)?;
            Ok(true)
        })
    }

    /// Shares the clax with `person` at `access`; the generation rises
    /// when that lowers their share.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn share(&self, person: &str, access: ShareAccess) -> Result<Sends> {
        self.change(|tx, st| {
            let held = st.record.shares.iter().find(|(p, _)| p == person);
            let held = held.map(|(_, a)| *a);
            if held == Some(access) {
                return Ok(Sends::default());
            }
            tx.execute(
                "INSERT OR REPLACE INTO shares (person, access) VALUES (?1, ?2)",
                params![person, access.as_str()],
            )?;
            st.load_shares(tx)?;
            st.bump();
            if held.is_some_and(|h| access < h) {
                st.raise();
            }
            Ok(st.sends(true))
        })
    }

    /// Stops sharing the clax with `person`, raising the generation when
    /// it was shared with them.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn unshare(&self, person: &str) -> Result<Sends> {
        self.change(|tx, st| {
            if tx.execute("DELETE FROM shares WHERE person = ?1", params![person])? == 0 {
                return Ok(Sends::default());
            }
            st.load_shares(tx)?;
            st.raise();
            Ok(st.sends(true))
        })
    }

    /// Sets the clax's general access: what anyone with its link may do
    /// (`None`: not shared by link) and whether the link is listed. The
    /// generation rises when the link is turned off or lowered.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn general_access(&self, link: Option<LinkAccess>, listed: bool) -> Result<Sends> {
        self.change(|_, st| {
            let held = st.record.link;
            if (held, st.record.listed) == (link, listed) {
                return Ok(Sends::default());
            }
            st.record.link = link;
            st.record.listed = listed;
            st.bump();
            if link_rank(link) < link_rank(held) {
                st.raise();
            }
            Ok(st.sends(true))
        })
    }

    /// Opens the clax's site to the world, or closes it. Either raises the
    /// generation (rule 3); closing takes access away (rule 4).
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn world(&self, open: bool) -> Result<Sends> {
        self.change(|_, st| {
            if st.record.world == open {
                return Ok(Sends::default());
            }
            st.record.world = open;
            st.raise();
            Ok(st.sends(!open))
        })
    }

    /// Rule 8's notice of what the instance says of `person` at a revision
    /// (their rights, `None` once removed, and whether they have a display
    /// name), from the instance signing with `instance_key`: ignored when
    /// the revision held is as large; the generation rises when it takes
    /// something from them (removal, narrower rights, the display name
    /// lost). A removed person asks as a guest until a newer revision
    /// reinstates them.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn person_notice(
        &self,
        person: &str,
        rights: PersonRights,
        instance_key: &VerifyingKey,
    ) -> Result<Sends> {
        self.change(|tx, st| {
            keep_key(tx, instance_key)?;
            take_person(tx, st, person, &rights)?;
            Ok(st.sends(true))
        })
    }

    /// Rule 13's notice that the clax's maker was removed (`down`) or
    /// reinstated, at the maker's `revision`: ignored when the takedown
    /// revision held is as large (kept apart from rule 8's); otherwise the
    /// clax is taken down or brought back, and the generation rises either
    /// way.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn maker_notice(
        &self,
        revision: u64,
        down: bool,
        instance_key: &VerifyingKey,
    ) -> Result<Sends> {
        self.change(|tx, st| {
            keep_key(tx, instance_key)?;
            if revision <= st.takedown_revision {
                return Ok(Sends::default());
            }
            st.takedown_revision = revision;
            if st.record.taken_down != down {
                st.record.taken_down = down;
                st.raise();
            }
            Ok(st.sends(down))
        })
    }

    /// Rule 7's notice that `session` ended, taken at `now`: the shell
    /// object remembers it, issues it no pass again, and tells its app
    /// object. A notice taken before changes nothing. The generation does
    /// not rise.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn session_ended(
        &self,
        session: &str,
        now: i64,
        instance_key: &VerifyingKey,
    ) -> Result<Sends> {
        self.change(|tx, _| {
            keep_key(tx, instance_key)?;
            let taken = tx.execute(
                "INSERT OR IGNORE INTO ended_sessions (session, learned) VALUES (?1, ?2)",
                params![session, now],
            )?;
            let app_ended = (taken == 1)
                .then(|| EndedSession {
                    session: session.to_owned(),
                    learned: now,
                })
                .into_iter()
                .collect();
            Ok(Sends {
                app_ended,
                ..Sends::default()
            })
        })
    }

    /// A pass for the session of `ticket` (rules 5 and 6), at `now`: issued
    /// at once when the instance has recorded the session here; else
    /// [`Issue::AskInstance`], the first half of a first pass. The ticket's
    /// revision and rights of its person are taken as a notice's.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn pass_for_ticket(&self, ticket: &str, now: i64) -> Result<Issued> {
        self.change(|tx, st| {
            let t = match verify_ticket(ticket, &instance_keys(tx)?, now) {
                Ok(t) => t,
                Err(e) => return Ok(st.issued(Issue::Refused(NoPass::Ticket(e)))),
            };
            take_person(tx, st, &t.claims().person, &t.claims().person_rights)?;
            let answer = by_ticket(tx, st, &t)?;
            Ok(st.issued(answer))
        })
    }

    /// The second half of a first pass (rule 6): the instance's `answer`,
    /// arriving at `now`, to the request for `ticket`'s session. The
    /// session is kept as recorded here when the instance recorded it, and
    /// the answer's revision and rights of its person are taken; the pass
    /// is handed out only while `ticket` is still alive.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn first_pass_recorded(
        &self,
        ticket: &str,
        answer: &Recorded,
        instance_key: &VerifyingKey,
        now: i64,
    ) -> Result<Issued> {
        self.change(|tx, st| {
            keep_key(tx, instance_key)?;
            take_person(tx, st, &answer.person, &answer.rights)?;
            if !answer.recorded {
                return Ok(st.issued(Issue::Refused(NoPass::InstanceRefused)));
            }
            tx.execute(
                "INSERT OR IGNORE INTO recorded_sessions (session, person, recorded)
                 VALUES (?1, ?2, ?3)",
                params![answer.session, answer.person, now],
            )?;
            let t = match verify_ticket(ticket, &instance_keys(tx)?, now) {
                Ok(t) => t,
                Err(e) => return Ok(st.issued(Issue::Refused(NoPass::Ticket(e)))),
            };
            let c = t.claims();
            if (&c.session, &c.person) != (&answer.session, &answer.person) {
                return Ok(st.issued(Issue::Refused(NoPass::OtherSession)));
            }
            let answer = by_ticket(tx, st, &t)?;
            Ok(st.issued(answer))
        })
    }

    /// Renews `old`, a pass of this clax, at `now` and the current
    /// generation (rules 5 and 11). A link pass is issued anew on the link
    /// alone. A session's pass with `ticket` (of the same session) is
    /// proved by it, as [`ShellAccess::pass_for_ticket`]; without one it
    /// keeps its `proved`, only within the re-proof limit and for a
    /// session the instance recorded here.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn renew(&self, old: &str, ticket: Option<&str>, now: i64) -> Result<Issued> {
        self.change(|tx, st| {
            let key = st.key().verifying_key();
            let p = match verify_pass(old, &[key], &st.clax, now) {
                Ok(p) => p,
                Err(e) => return st.refused(NoPass::Pass(e)),
            };
            let Holder::Session(holder) = &p.claims().holder else {
                return Ok(st.issued(link_issue(st, now)?));
            };
            if let Some(ticket) = ticket {
                let t = match verify_ticket(ticket, &instance_keys(tx)?, now) {
                    Ok(t) => t,
                    Err(e) => return st.refused(NoPass::Ticket(e)),
                };
                let c = t.claims();
                if (&c.session, &c.person) != (&holder.session, &holder.person) {
                    return st.refused(NoPass::OtherSession);
                }
                take_person(tx, st, &c.person, &c.person_rights)?;
                let answer = by_ticket(tx, st, &t)?;
                return Ok(st.issued(answer));
            }
            if ended(tx, &holder.session)? {
                return st.refused(NoPass::SessionEnded);
            }
            if !recorded(tx, &holder.session)? {
                return st.refused(NoPass::NotRecorded);
            }
            let level = match admits(tx, st, &holder.person)? {
                Ok(l) => l,
                Err(e) => return st.refused(e),
            };
            let Some(session) = p.session_pass() else {
                return st.refused(NoPass::NotRecorded);
            };
            match session.renew_without_ticket(level, st.generation, now) {
                Ok(claims) => Ok(st.issued(st.sign(&claims)?)),
                Err(RenewRefused::SessionExpired) => st.refused(NoPass::SessionExpired),
                Err(RenewRefused::NeedsTicket) => st.refused(NoPass::NeedsTicket),
            }
        })
    }

    /// A link pass, proved at `now`, while the clax is shared by link and
    /// not taken down.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn link_pass(&self, now: i64) -> Result<Issued> {
        self.change(|_, st| Ok(st.issued(link_issue(st, now)?)))
    }

    /// The claims of `pass` at `now`, read alone, when it is one this
    /// clax's key signed for this clax; `None` for any other. Whether it
    /// is served is not decided here.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn pass_claims(&self, pass: &str, now: i64) -> Result<Option<PassClaims>> {
        let st = State::load(&self.conn)?.ok_or(CoreError::NotFound)?;
        Ok(
            verify_pass(pass, &[st.key().verifying_key()], &st.clax, now)
                .ok()
                .map(Verified::into_claims),
        )
    }

    /// What the store holds of `person` (rule 8), read alone; `None`
    /// before any ticket, notice or rule 6 answer named them.
    ///
    /// # Errors
    /// The database's.
    pub fn person(&self, person: &str) -> Result<Option<PersonRights>> {
        person_rights(&self.conn, person)
    }

    /// The record as the instance's replica takes it, as it stands, read
    /// alone: it changes nothing and does not fence the import.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn replica(&self) -> Result<Replica> {
        Ok(State::load(&self.conn)?
            .ok_or(CoreError::NotFound)?
            .replica())
    }

    /// What the alarm sends now: the generation, until the app object
    /// confirms it (rule 4); each ended session it has not confirmed taking
    /// (rule 7); the record, until the instance confirms its version.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn owed(&self) -> Result<Sends> {
        self.change(|tx, st| {
            let mut q = tx.prepare_cached(
                "SELECT session, learned FROM ended_sessions WHERE app_took = 0 ORDER BY session",
            )?;
            let app_ended = q
                .query_map([], |r| {
                    Ok(EndedSession {
                        session: r.get(0)?,
                        learned: r.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Sends {
                app: (st.app_confirmed < st.generation).then(|| st.to_app()),
                app_ended,
                instance: (st.instance_confirmed < st.version).then(|| st.replica()),
                confirm: None,
            })
        })
    }

    /// The answer to the app object's question for the generation (rule
    /// 3), at `now`: the generation and the sessions that ended within the
    /// hard limit (rule 7).
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn app_asks(&self, now: i64) -> Result<AppAnswer> {
        self.change(|tx, st| {
            let mut q = tx.prepare_cached(
                "SELECT session, learned FROM ended_sessions WHERE learned >= ?1
                  ORDER BY session",
            )?;
            let ended = q
                .query_map(params![now - HARD_LIMIT_S], |r| {
                    Ok(EndedSession {
                        session: r.get(0)?,
                        learned: r.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(AppAnswer {
                app: st.to_app(),
                ended,
            })
        })
    }

    /// The app object's confirmation that it keeps `generation` and took
    /// each of `ended`: the largest generation it confirmed, which a
    /// smaller confirmation does not lower.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn app_confirms(&self, generation: Option<u64>, ended: &[String]) -> Result<u64> {
        self.change(|tx, st| {
            if let Some(g) = generation {
                st.app_confirmed = st.app_confirmed.max(g.min(st.generation));
            }
            for session in ended {
                tx.execute(
                    "UPDATE ended_sessions SET app_took = 1 WHERE session = ?1",
                    params![session],
                )?;
            }
            Ok(st.app_confirmed)
        })
    }

    /// The instance's confirmation that its replica keeps `version`.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn instance_confirms(&self, version: u64) -> Result<()> {
        self.change(|_, st| {
            st.instance_confirmed = st.instance_confirmed.max(version.min(st.version));
            Ok(())
        })
    }

    /// Takes `msg`, a message from the clax's app object
    /// (`clax_core::access::messages`), at `now`: what to send it back.
    /// Its acknowledgements are confirmations
    /// ([`ShellAccess::app_confirms`]); its question for the generation is
    /// answered with the generation and the sessions that ended within the
    /// hard limit ([`ShellAccess::app_asks`]), echoing its nonce; its ask
    /// to renew a pass is answered by [`ShellAccess::renew`] without a
    /// ticket, followed by a generation the renewal raised.
    ///
    /// # Errors
    /// [`CoreError::NotFound`] before the import; the database's.
    pub fn app_message(&self, msg: &messages::ToShell, now: i64) -> Result<Vec<messages::ToApp>> {
        Ok(match msg {
            messages::ToShell::GenerationKept { generation } => {
                self.app_confirms(Some(*generation), &[])?;
                Vec::new()
            }
            messages::ToShell::SessionEndedKept { session } => {
                self.app_confirms(None, std::slice::from_ref(session))?;
                Vec::new()
            }
            messages::ToShell::AskGeneration { nonce } => {
                vec![messages::ToApp::GenerationAnswer(
                    self.app_asks(now)?.message(*nonce),
                )]
            }
            messages::ToShell::Renew { pass, generation } => {
                let issued = self.renew(pass, None, now)?;
                let mut out = vec![messages::ToApp::Renewed(issued.renewed(pass, *generation))];
                out.extend(issued.sends.to_app());
                out
            }
        })
    }
}

impl ToApp {
    /// The generation as the app object takes it.
    pub fn message(&self) -> messages::Generation {
        messages::Generation {
            generation: self.generation,
            open: self.open,
            shell_key: self.key.into(),
        }
    }
}

impl EndedSession {
    /// The ended session as the app object takes it.
    pub fn message(&self) -> messages::EndedSession {
        messages::EndedSession {
            session: self.session.clone(),
            learned_at: self.learned,
        }
    }
}

impl AppAnswer {
    /// The answer to the app object's question with `nonce`.
    pub fn message(&self, nonce: u64) -> messages::GenerationAnswer {
        messages::GenerationAnswer {
            nonce,
            current: self.app.message(),
            ended: self.ended.iter().map(EndedSession::message).collect(),
        }
    }
}

impl Sends {
    /// What these sends owe the app object, as it takes them: the
    /// generation, then each ended session.
    pub fn to_app(&self) -> Vec<messages::ToApp> {
        (self.app.iter())
            .map(|g| messages::ToApp::Generation(g.message()))
            .chain((self.app_ended.iter()).map(|e| messages::ToApp::SessionEnded(e.message())))
            .collect()
    }
}

impl Issued {
    /// A renewal's answer to the app object's ask for `pass` at
    /// `generation`: the renewed pass, or `None` when it was refused.
    pub fn renewed(&self, pass: &str, generation: u64) -> messages::Renewed {
        messages::Renewed {
            pass: pass.to_owned(),
            generation,
            renewed: match &self.answer {
                Issue::Pass(p) => Some(p.expose().to_owned()),
                Issue::AskInstance { .. } | Issue::Refused(_) => None,
            },
        }
    }
}

/// Applies every migration of [`migrations::MIGRATIONS`] past the
/// database's `user_version`, each in its own `IMMEDIATE` transaction that
/// re-reads the version. Refuses a store whose schema is newer than this
/// build knows.
fn migrate(conn: &Connection) -> Result<()> {
    let known = migrations::MIGRATIONS.len() as u32;
    loop {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let version: u32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > known {
            return Err(CoreError::SchemaNewer {
                found: version,
                known,
            });
        }
        if version == known {
            tx.commit()?;
            return Ok(());
        }
        tx.execute_batch(migrations::MIGRATIONS[version as usize])?;
        tx.pragma_update(None, "user_version", version + 1)?;
        tx.commit()?;
    }
}
