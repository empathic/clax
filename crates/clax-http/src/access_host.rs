//! Where each clax's access record lives (the access design of 2026-12-17,
//! "Access lives with the clax"): an [`AccessHost`] runs an [`AccessOp`] on
//! one clax's access store (`clax_store::shell_access`). The daemon's is
//! [`LocalAccess`], a SQLite file per clax in the home, in process; the
//! Worker's calls the clax's shell object. Every deployment wraps its host
//! in [`MovingAccess`], which moves a clax's record out of the instance's
//! rows before its store's first call.
//!
//! # The move
//!
//! [`MovingAccess`] moves a clax's record under a per-clax lock, each step
//! its own transaction, so a crash after any one leaves something the next
//! call or pass finishes:
//!
//! 1. mark it moving (`Store::access_moving`): from here a deleted clax's
//!    store is erased by the pass, whatever else happened;
//! 2. export the record from the instance's rows (`Store::export_access`);
//! 3. import it, with a signing seed from the platform's random source: an
//!    import overwrites until the store's first other operation, so one
//!    made again after a crash takes the rows again;
//! 4. mark it moved (`Store::access_moved`);
//! 5. when the clax was deleted meanwhile, erase its store, forget the
//!    move, and answer `NotFound`.
//!
//! [`pass`] moves the claxen that have not moved yet, a batch at a time,
//! and erases the stores of the deleted ones; it says when nothing is
//! owed, which is when every clax has moved. The Worker's instance runs it
//! from its alarm, the daemon as it starts.
//!
//! # Changes and the replica
//!
//! A route that changes a clax's access calls [`change_access`]: the
//! store's answer first, then the instance's own rows and audit written
//! from it in one transaction (`Store::answered`, taking only a larger
//! record version), then the version confirmed to the store. A change
//! answers the record whenever the instance has not confirmed its version,
//! so the next change of a clax repairs rows a crash left behind; the
//! Worker's shell object also sends it from its alarm until confirmed
//! (`crate::access_host`'s callers in `clax-worker`).
//!
//! # The app object
//!
//! What a store owes its app object (a generation, the sessions that
//! ended) is delivered by the host after the operation, through the
//! deployment's [`AppLink`] (`crate::app_access`): in process on a local
//! daemon, to the clax's artifact object on the Worker. A change that
//! takes access away is answered once the app object kept the new
//! generation, or as kept and not confirmed by the site (rule 4,
//! [`AccessReply::unconfirmed`]); what is not confirmed stays owed and is
//! delivered again ([`AccessOp::Owed`]). An app object's own asks come as
//! [`AccessOp::App`], answered in the reply ([`AccessReply::to_app`]).

use crate::app_access::{AppLink, Now, settle};
use crate::error::ApiError;
use crate::state::AppState;
use clax_core::access::VerifyingKey;
use clax_core::access::messages::{ToApp, ToShell};
use clax_core::content::ArtifactLocks;
use clax_core::{ArtifactId, CoreError, Result};
use clax_store::Store;
use clax_store::hosted::LinkAccess;
use clax_store::shares::ShareAccess;
use clax_store::shell_access::{Import, Record, Replica, ShellAccess};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A clax's record as it crosses to its host: shares as `(public ID,
/// access)`, the link's access by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireRecord {
    pub maker: Option<String>,
    pub taken_down: bool,
    pub shares: Vec<(String, String)>,
    pub link: Option<String>,
    pub listed: bool,
    pub world: bool,
}

/// The record for the instance's replica, as it crosses back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireReplica {
    pub clax: String,
    pub version: u64,
    pub generation: u64,
    pub record: WireRecord,
}

/// The instance's rows of a clax, as its store's import takes them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WireImport {
    pub clax: String,
    pub owner: String,
    pub hosted: bool,
    pub record: WireRecord,
    pub takedown_revision: u64,
    /// The key the instance signs tickets with, in hex.
    pub instance_key: String,
}

fn bad(what: &str) -> CoreError {
    CoreError::invalid(
        "invalid_record",
        format!("a record's {what} does not parse"),
    )
}

impl From<&Record> for WireRecord {
    fn from(r: &Record) -> WireRecord {
        WireRecord {
            maker: r.maker.clone(),
            taken_down: r.taken_down,
            shares: (r.shares.iter())
                .map(|(p, a)| (p.clone(), a.as_str().to_string()))
                .collect(),
            link: r.link.map(|l| l.as_str().to_string()),
            listed: r.listed,
            world: r.world,
        }
    }
}

impl TryFrom<&WireRecord> for Record {
    type Error = CoreError;
    fn try_from(w: &WireRecord) -> Result<Record> {
        Ok(Record {
            maker: w.maker.clone(),
            taken_down: w.taken_down,
            shares: (w.shares.iter())
                .map(|(p, a)| {
                    Ok((
                        p.clone(),
                        ShareAccess::parse(a).ok_or_else(|| bad("share"))?,
                    ))
                })
                .collect::<Result<_>>()?,
            link: match &w.link {
                None => None,
                Some(l) => Some(LinkAccess::parse(l).ok_or_else(|| bad("link"))?),
            },
            listed: w.listed,
            world: w.world,
        })
    }
}

impl From<&Replica> for WireReplica {
    fn from(r: &Replica) -> WireReplica {
        WireReplica {
            clax: r.clax.clone(),
            version: r.version,
            generation: r.generation,
            record: WireRecord::from(&r.record),
        }
    }
}

impl TryFrom<&WireReplica> for Replica {
    type Error = CoreError;
    fn try_from(w: &WireReplica) -> Result<Replica> {
        Ok(Replica {
            clax: w.clax.clone(),
            version: w.version,
            generation: w.generation,
            record: Record::try_from(&w.record)?,
        })
    }
}

pub(crate) fn key_hex(k: &VerifyingKey) -> String {
    k.to_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn key_of(hex: &str) -> Result<VerifyingKey> {
    let mut out = [0u8; 32];
    if hex.len() != 64 {
        return Err(bad("instance key"));
    }
    for (i, b) in out.iter_mut().enumerate() {
        *b = (hex.get(2 * i..2 * i + 2))
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .ok_or_else(|| bad("instance key"))?;
    }
    Ok(VerifyingKey::from_bytes(out))
}

impl From<&Import> for WireImport {
    fn from(i: &Import) -> WireImport {
        WireImport {
            clax: i.clax.clone(),
            owner: i.owner.clone(),
            hosted: i.hosted,
            record: WireRecord::from(&i.record),
            takedown_revision: i.takedown_revision,
            instance_key: key_hex(&i.instance_key),
        }
    }
}

impl TryFrom<&WireImport> for Import {
    type Error = CoreError;
    fn try_from(w: &WireImport) -> Result<Import> {
        Ok(Import {
            clax: w.clax.clone(),
            owner: w.owner.clone(),
            hosted: w.hosted,
            record: Record::try_from(&w.record)?,
            takedown_revision: w.takedown_revision,
            instance_key: key_of(&w.instance_key)?,
        })
    }
}

/// One operation on a clax's access store.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AccessOp {
    /// The record from the instance's rows: the only operation that makes
    /// a store, taken until the store's first other operation.
    Import { import: WireImport },
    /// Shares the clax with `person` (a public ID) at `access`.
    Share { person: String, access: String },
    /// Stops sharing the clax with `person`.
    Unshare { person: String },
    /// Its link's access (`None`: not shared by link) and listing.
    General { link: Option<String>, listed: bool },
    /// Opens its site to the world, or closes it.
    World { open: bool },
    /// The record the instance has not confirmed, if any: what a pass and
    /// a store's resend take.
    Owed,
    /// The record as it stands, read alone (a test's probe).
    Record,
    /// The instance's replica keeps `version`.
    Confirmed { version: u64 },
    /// Rule 8: what the instance, signing with `instance_key` (hex), says
    /// of `person` at `revision`: their rights as set (`Rights::to_json`;
    /// `None` once removed) and whether they have a display name.
    PersonNotice {
        person: String,
        revision: u64,
        rights: Option<serde_json::Value>,
        named: bool,
        instance_key: String,
    },
    /// Rule 13: the clax's maker was removed (`down`) or reinstated, at
    /// their `revision`.
    MakerNotice {
        revision: u64,
        down: bool,
        instance_key: String,
    },
    /// Rule 7: `session` (an audit ID) ended; sent at `at`, Unix seconds.
    SessionEnded {
        session: String,
        at: i64,
        instance_key: String,
    },
    /// What the clax's app object says to its shell object: answered in
    /// [`AccessReply::to_app`], never by a call back.
    App { messages: Vec<ToShell> },
    /// Rules 5 and 6: a pass for the session of `ticket`, answered in
    /// [`AccessReply::issue`].
    PassForTicket { ticket: String },
    /// Rule 6's second half: the instance's answer to the record a
    /// [`WireIssue::AskInstance`] asked for, and the ticket it was for.
    FirstPassRecorded {
        ticket: String,
        answer: crate::access_notices::WireRecorded,
    },
    /// A link pass, while the clax is shared by link.
    LinkPass,
    /// Holds `pass` for a browser to fetch once with the code whose
    /// SHA-256 (hex) is `hash`, beside site state `state`
    /// (`ShellAccess::hold_pass`): the instance hands out only the code.
    HoldPass {
        hash: String,
        pass: String,
        state: String,
    },
    /// The pass held for `code` beside `state`, answered in
    /// [`AccessReply::issue`] (a refusal for a code spent, expired,
    /// unknown or bound to another state); the code is spent.
    RedeemCode { code: String, state: String },
}

/// What a request for a pass gets ([`clax_store::shell_access::Issue`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "issue", rename_all = "snake_case")]
pub enum WireIssue {
    Pass {
        pass: String,
    },
    /// Rule 6: the instance records a first pass of `session` first.
    AskInstance {
        session: String,
        person: String,
    },
    /// No pass, and why (`NoPass` as `Debug` writes it).
    Refused {
        why: String,
    },
}

impl From<&clax_store::shell_access::Issue> for WireIssue {
    fn from(i: &clax_store::shell_access::Issue) -> WireIssue {
        use clax_store::shell_access::Issue;
        match i {
            Issue::Pass(p) => WireIssue::Pass {
                pass: p.expose().to_string(),
            },
            Issue::AskInstance { session, person } => WireIssue::AskInstance {
                session: session.clone(),
                person: person.clone(),
            },
            Issue::Refused(why) => WireIssue::Refused {
                why: format!("{why:?}"),
            },
        }
    }
}

/// What an operation answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessReply {
    /// An import was taken (`false`: the store ran another operation
    /// first, and kept its record).
    #[serde(default)]
    pub imported: bool,
    /// The record for the instance's replica: after a change, whenever the
    /// instance has not confirmed its version.
    #[serde(default)]
    pub replica: Option<WireReplica>,
    /// Rule 4: the change took access away, and the site has not confirmed
    /// this generation; it is sent again until it does.
    #[serde(default)]
    pub unconfirmed: Option<u64>,
    /// The shell object's answers to [`AccessOp::App`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to_app: Vec<ToApp>,
    /// The answer to a request for a pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<WireIssue>,
    /// With a session's pass issued, whom it is for: what a clax's own
    /// server takes the pass's holder as (`crate::shell_gate`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<WireHolder>,
}

/// The holder of a session's pass, as [`AccessReply::holder`] carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireHolder {
    /// The session's audit ID.
    pub session: String,
    /// The person's public ID.
    pub person: String,
    /// The pass's level, as `Level::as_str` writes it.
    pub level: String,
    /// The clax's generation the pass was issued at.
    pub generation: u64,
    /// The issue time of the ticket the pass was last proved with, Unix
    /// seconds.
    pub proved: i64,
}

impl WireHolder {
    /// The holder of `claims`, a session's pass; `None` for a link pass.
    pub fn of(claims: &clax_core::access::PassClaims) -> Option<WireHolder> {
        let clax_core::access::Holder::Session(h) = &claims.holder else {
            return None;
        };
        Some(WireHolder {
            session: h.session.clone(),
            person: h.person.clone(),
            level: claims.level.as_str().to_string(),
            generation: claims.generation,
            proved: claims.proved,
        })
    }
}

/// An operation run on a store, before what it owes its app object is
/// delivered ([`deliver`]).
pub struct Applied {
    pub reply: AccessReply,
    /// The clax whose app object is owed `app`.
    pub clax: String,
    /// What the store owes its app object.
    pub app: Vec<ToApp>,
    /// Rule 4: the generation the change that took access away waits for.
    pub confirm: Option<u64>,
}

impl Applied {
    fn reply(reply: AccessReply) -> Applied {
        Applied {
            reply,
            clax: String::new(),
            app: Vec::new(),
            confirm: None,
        }
    }
}

/// Runs `op` on `shell`, a clax's store, at `now`; `seed` makes the signing
/// seed an import needs. What it owes the instance is the reply's; what it
/// owes its app object is [`Applied::app`], for [`deliver`].
///
/// # Errors
/// The store's; `NotFound` before the import.
pub fn apply(
    shell: &ShellAccess,
    op: AccessOp,
    seed: impl FnOnce() -> [u8; 32],
    now: i64,
) -> Result<Applied> {
    let sends = match op {
        AccessOp::Import { import } => {
            let imported = shell.import(&Import::try_from(&import)?, seed())?;
            // The record it made, for the instance to take its version.
            let replica = match imported {
                true => Some(WireReplica::from(&shell.replica()?)),
                false => None,
            };
            return Ok(Applied::reply(AccessReply {
                imported,
                replica,
                ..AccessReply::default()
            }));
        }
        AccessOp::Confirmed { version } => {
            shell.instance_confirms(version)?;
            return Ok(Applied::reply(AccessReply::default()));
        }
        AccessOp::Record => {
            return Ok(Applied::reply(AccessReply {
                replica: Some(WireReplica::from(&shell.replica()?)),
                ..AccessReply::default()
            }));
        }
        AccessOp::App { messages } => {
            return Ok(Applied::reply(AccessReply {
                to_app: take_from_app(shell, &messages, now)?,
                ..AccessReply::default()
            }));
        }
        AccessOp::Owed => shell.owed()?,
        AccessOp::Share { person, access } => {
            let access = ShareAccess::parse(&access).ok_or_else(|| bad("share"))?;
            shell.share(&person, access)?
        }
        AccessOp::Unshare { person } => shell.unshare(&person)?,
        AccessOp::General { link, listed } => {
            let link = match link {
                None => None,
                Some(l) => Some(LinkAccess::parse(&l).ok_or_else(|| bad("link"))?),
            };
            shell.general_access(link, listed)?
        }
        AccessOp::World { open } => shell.world(open)?,
        AccessOp::PersonNotice {
            person,
            revision,
            rights,
            named,
            instance_key,
        } => {
            let rights = rights
                .as_ref()
                .map(clax_core::rights::Rights::parse_internal)
                .transpose()?;
            let facts = clax_core::access::PersonRights {
                revision,
                rights,
                named,
            };
            shell.person_notice(&person, facts, &key_of(&instance_key)?)?
        }
        AccessOp::MakerNotice {
            revision,
            down,
            instance_key,
        } => shell.maker_notice(revision, down, &key_of(&instance_key)?)?,
        AccessOp::SessionEnded {
            session,
            at,
            instance_key,
        } => shell.session_ended(&session, at, &key_of(&instance_key)?)?,
        AccessOp::PassForTicket { ticket } => {
            return issued(shell, shell.pass_for_ticket(&ticket, now)?, now);
        }
        AccessOp::FirstPassRecorded { ticket, answer } => {
            let (recorded, key) = answer.parse()?;
            return issued(
                shell,
                shell.first_pass_recorded(&ticket, &recorded, &key, now)?,
                now,
            );
        }
        AccessOp::LinkPass => return issued(shell, shell.link_pass(now)?, now),
        AccessOp::HoldPass { hash, pass, state } => {
            shell.hold_pass(&hash, &pass, &state, now)?;
            return Ok(Applied::reply(AccessReply::default()));
        }
        AccessOp::RedeemCode { code, state } => {
            let issue =
                match shell.redeem_code(&clax_core::secret::sha256_hex(&code), &state, now)? {
                    Some(pass) => WireIssue::Pass { pass },
                    None => WireIssue::Refused {
                        why: "Code".to_string(),
                    },
                };
            return Ok(Applied::reply(AccessReply {
                issue: Some(issue),
                ..AccessReply::default()
            }));
        }
    };
    // Every operation sends again what an earlier one left owed.
    let owed = match (&sends.instance, sends.to_app().is_empty()) {
        (Some(_), false) => None,
        _ => Some(shell.owed()?),
    };
    let app = match &owed {
        Some(o) if sends.to_app().is_empty() => o.to_app(),
        _ => sends.to_app(),
    };
    let replica = match (sends.instance, owed) {
        (Some(r), _) => Some(r),
        (None, o) => o.and_then(|o| o.instance),
    };
    let clax = match &replica {
        Some(r) => r.clax.clone(),
        None if app.is_empty() => String::new(),
        None => shell.replica()?.clax,
    };
    Ok(Applied {
        reply: AccessReply {
            replica: replica.as_ref().map(WireReplica::from),
            unconfirmed: sends.confirm,
            ..AccessReply::default()
        },
        clax,
        app,
        confirm: sends.confirm,
    })
}

/// A request for a pass's answer: the issue, with what it owes the
/// instance and the app object (a ticket that lowered its person's rights
/// raised the generation), and a session's pass's holder at `now`.
fn issued(shell: &ShellAccess, i: clax_store::shell_access::Issued, now: i64) -> Result<Applied> {
    let holder = match &i.answer {
        clax_store::shell_access::Issue::Pass(p) => shell
            .pass_claims(p.expose(), now)?
            .as_ref()
            .and_then(WireHolder::of),
        _ => None,
    };
    let app = i.sends.to_app();
    let replica = match i.sends.instance {
        Some(r) => Some(r),
        None => shell.owed()?.instance,
    };
    let clax = match &replica {
        Some(r) => r.clax.clone(),
        None if app.is_empty() => String::new(),
        None => shell.replica()?.clax,
    };
    Ok(Applied {
        reply: AccessReply {
            replica: replica.as_ref().map(WireReplica::from),
            issue: Some(WireIssue::from(&i.answer)),
            holder,
            ..AccessReply::default()
        },
        clax,
        app,
        confirm: None,
    })
}

/// The shell object takes `messages` from its app object at `now`: what it
/// owes the app object back.
///
/// # Errors
/// The store's.
pub fn take_from_app(shell: &ShellAccess, messages: &[ToShell], now: i64) -> Result<Vec<ToApp>> {
    let mut out = Vec::new();
    for m in messages {
        out.extend(shell.app_message(m, now)?);
    }
    Ok(out)
}

/// The reply of `applied` once its delivery ended: rule 4's generation
/// left unconfirmed when the app object has not confirmed keeping it.
///
/// # Errors
/// The store's.
pub fn finish(shell: &ShellAccess, mut applied: Applied) -> Result<AccessReply> {
    if let Some(g) = applied.confirm {
        let confirmed = shell.app_confirms(None, &[])?;
        applied.reply.unconfirmed = (g > confirmed).then_some(g);
    }
    Ok(applied.reply)
}

/// Delivers what `applied` owes its app object through `link`, the shell
/// object's side run by `shell` (a message from the app object taken, as
/// [`take_from_app`]); a delivery that fails is logged and stays owed.
pub async fn deliver<F, Fut>(link: &dyn AppLink, applied: &Applied, shell: F)
where
    F: FnMut(Vec<ToShell>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<ToApp>>>,
{
    if applied.app.is_empty() {
        return;
    }
    let Ok(aid) = ArtifactId::parse(&applied.clax) else {
        return;
    };
    if let Err(e) = settle(link, &aid, applied.app.clone(), shell).await {
        tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object was not told its access");
    }
}

/// Runs operations on claxen's access stores. Only [`AccessOp::Import`]
/// makes a store; any other operation on a clax that has none is
/// `NotFound`.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait AccessHost: Send + Sync {
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> Result<AccessReply>;

    /// Moves clax `aid`'s record to its store now, if it has not moved
    /// (see the module docs' The move): before a copy of the clax goes to
    /// its own server, whose app object asks that store. A host that moves
    /// nothing has nothing to do.
    ///
    /// # Errors
    /// `NotFound` for a clax that is missing or deleted; the stores'.
    async fn ensure_moved(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }

    /// Removes clax `aid`'s store, when it has one.
    async fn erase(&self, aid: &ArtifactId) -> Result<()>;
}

/// Each clax's store as a SQLite file in the home
/// ([`clax_core::Home::access_path`]), opened for each call on a blocking
/// thread, and its app object in process ([`crate::app_access::AppSites`]).
#[cfg(not(target_arch = "wasm32"))]
pub struct LocalAccess {
    home: clax_core::Home,
    apps: Arc<dyn AppLink>,
    now: Now,
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalAccess {
    /// The stores in `home`, their app objects reached by `apps`, at the
    /// time `now` gives.
    pub fn new(home: clax_core::Home, apps: Arc<dyn AppLink>, now: Now) -> LocalAccess {
        LocalAccess { home, apps, now }
    }

    /// The stores in `store`'s home, with app objects of their own, on
    /// `store`'s clock.
    pub fn of(store: &Arc<Store>) -> LocalAccess {
        LocalAccess::new(store.home().clone(), local_apps(store), now_of(store))
    }

    /// Runs `f` on `path`'s store on a blocking thread.
    async fn blocking<T: Send + 'static>(
        path: std::path::PathBuf,
        f: impl FnOnce(&ShellAccess) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        clax_rt::spawn_blocking(move || f(&ShellAccess::open(&path)?))
            .await
            .map_err(|_| CoreError::TaskFailed)?
    }
}

/// The app objects of a local daemon over `store`: their facts in files in
/// its home, on its clock.
#[cfg(not(target_arch = "wasm32"))]
pub fn local_apps(store: &Arc<Store>) -> Arc<crate::app_access::AppSites> {
    let facts = crate::app_access::FileFacts {
        home: store.home().clone(),
    };
    Arc::new(crate::app_access::AppSites::new(
        Arc::new(facts),
        now_of(store),
    ))
}

/// The time on `store`'s clock, Unix seconds.
pub fn now_of(store: &Arc<Store>) -> Now {
    let st = store.clone();
    Arc::new(move || st.now_utc().timestamp())
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl AccessHost for LocalAccess {
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> Result<AccessReply> {
        let path = self.home.access_path(aid);
        if !matches!(op, AccessOp::Import { .. }) && !path.exists() {
            return Err(CoreError::NotFound);
        }
        let now = (self.now)();
        let applied = Self::blocking(path.clone(), move |shell| {
            apply(shell, op, clax_core::secret::random_bytes::<32>, now)
        })
        .await?;
        if applied.app.is_empty() && applied.confirm.is_none() {
            return Ok(applied.reply);
        }
        deliver(&*self.apps, &applied, |back| {
            let now = (self.now)();
            Self::blocking(path.clone(), move |shell| take_from_app(shell, &back, now))
        })
        .await;
        Self::blocking(path, move |shell| finish(shell, applied)).await
    }

    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.apps.erase(aid).await?;
        let path = self.home.access_path(aid);
        clax_rt::spawn_blocking(move || -> Result<()> {
            for suffix in ["", "-wal", "-shm"] {
                let mut p = path.clone().into_os_string();
                p.push(suffix);
                match std::fs::remove_file(&p) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            // The clax's directory too, when nothing else is in it.
            if let Some(dir) = path.parent() {
                let _ = std::fs::remove_dir(dir);
            }
            Ok(())
        })
        .await
        .map_err(|_| CoreError::TaskFailed)?
    }
}

/// A host with no stores: every call fails. What a server that keeps no
/// clax's record starts with (a clax's own server, and the Worker's until
/// its own replaces it).
pub struct NoAccess;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AccessHost for NoAccess {
    async fn call(&self, _aid: &ArtifactId, _op: AccessOp) -> Result<AccessReply> {
        Err(CoreError::Io(std::io::Error::other(
            "this host keeps no clax's access record",
        )))
    }

    async fn erase(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }
}

/// `inner`, with each clax's record moved from the instance (`store`)
/// before its store's first call (see the module docs' The move).
pub struct MovingAccess<H: AccessHost> {
    inner: H,
    store: Arc<Store>,
    hosted: bool,
    moving: ArtifactLocks,
}

impl<H: AccessHost> MovingAccess<H> {
    /// `inner` over `store`, the instance's, `hosted` for a hosted one.
    pub fn new(inner: H, store: Arc<Store>, hosted: bool) -> MovingAccess<H> {
        MovingAccess {
            inner,
            store,
            hosted,
            moving: ArtifactLocks::default(),
        }
    }

    async fn moved(&self, aid: &ArtifactId) -> Result<bool> {
        let id = aid.clone();
        Ok(self.store.call(move |st| st.access_state(&id)).await?.moved)
    }

    /// Moves `aid`'s record to its store, unless another call did first.
    async fn move_record(&self, aid: &ArtifactId) -> Result<()> {
        let _held = self.moving.lock(aid).await;
        if self.moved(aid).await? {
            return Ok(());
        }
        let (id, hosted) = (aid.clone(), self.hosted);
        let import = self
            .store
            .call(move |st| {
                st.access_moving(&id)?;
                st.export_access(&id, hosted)
            })
            .await?;
        let op = AccessOp::Import {
            import: WireImport::from(&import),
        };
        let reply = self.inner.call(aid, op).await?;
        // The record the import made holds the very rows the instance sent:
        // the rows take its version as they are, and the store is told they
        // hold it, so it owes the instance nothing for the move (a shell
        // object would send the record from its alarm otherwise). One not
        // confirmed now is sent again by the next operation, or the alarm.
        let version = reply.replica.as_ref().map_or(0, |r| r.version);
        let id = aid.clone();
        self.store
            .call(move |st| st.access_moved(&id, version))
            .await?;
        if version > 0
            && let Err(e) = self.inner.call(aid, AccessOp::Confirmed { version }).await
        {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a moved clax's record was not confirmed");
        }
        // Deleted while it moved: the store the import made goes too.
        if let Err(CoreError::NotFound) = self.moved(aid).await {
            self.erase(aid).await?;
            return Err(CoreError::NotFound);
        }
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl<H: AccessHost> AccessHost for MovingAccess<H> {
    /// `NotFound` for a clax that is missing or deleted, before its store
    /// is reached.
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> Result<AccessReply> {
        self.ensure_moved(aid).await?;
        self.inner.call(aid, op).await
    }

    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        if self.moved(aid).await? {
            return Ok(());
        }
        self.move_record(aid).await
    }

    /// Erases `aid`'s store, then forgets its move.
    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.inner.erase(aid).await?;
        let id = aid.clone();
        self.store.call(move |st| st.access_erased(&id)).await
    }
}

/// The host a deployment starts with: natively each clax's file in
/// `home`; on the Worker none, until its own replaces it.
pub fn default_host(
    store: &Arc<Store>,
    home: &clax_core::Home,
    hosted: bool,
    apps: &Arc<crate::app_access::AppSites>,
) -> Arc<dyn AccessHost> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Arc::new(MovingAccess::new(
            LocalAccess::new(home.clone(), apps.clone(), now_of(store)),
            store.clone(),
            hosted,
        ))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (home, apps);
        Arc::new(MovingAccess::new(NoAccess, store.clone(), hosted))
    }
}

/// Takes `replica`, a record clax `aid`'s store sent, into the instance's
/// rows; a clax whose rows took it is told to its site's copy
/// (`Event::SiteRows`). Whether the rows took it. The caller confirms its
/// version to the store.
///
/// # Errors
/// The store's.
pub async fn take_replica(s: &AppState, aid: &ArtifactId, replica: &WireReplica) -> Result<bool> {
    let r = Replica::try_from(replica)?;
    if r.clax != aid.as_str() {
        return Err(CoreError::invalid(
            "invalid_record",
            "a record of another clax",
        ));
    }
    let taken = s.store.call(move |st| st.take_access_replica(&r)).await?;
    if taken {
        s.events.publish(clax_core::Event::SiteRows {
            artifact_id: aid.as_str().to_string(),
        });
    }
    Ok(taken)
}

/// One step of the pass over every clax: moves up to `limit` claxen that
/// have not moved, taking what each owes the instance, and erases the
/// stores of up to `limit` deleted ones, logging each that fails. `None`
/// when nothing was owed (every clax has moved), else how many it moved or
/// erased: 0 when every one failed, which a caller does not repeat at once.
pub async fn pass(s: &AppState, limit: usize) -> Option<usize> {
    let due = match s.store.call(move |st| st.access_due(limit)).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "the claxen whose access is to move were not read");
            return Some(0);
        }
    };
    if due.is_empty() {
        return None;
    }
    let mut done = 0;
    for aid in &due.moves {
        let out = match s.access.call(aid, AccessOp::Owed).await {
            Ok(AccessReply {
                replica: Some(r), ..
            }) => match take_replica(s, aid, &r).await {
                Ok(_) => {
                    let version = r.version;
                    s.access
                        .call(aid, AccessOp::Confirmed { version })
                        .await
                        .map(drop)
                }
                Err(e) => Err(e),
            },
            Ok(_) | Err(CoreError::NotFound) => Ok(()),
            Err(e) => Err(e),
        };
        match out {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's access did not move to its shell")
            }
        }
    }
    for aid in &due.erases {
        match s.access.erase(aid).await {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a deleted clax's shell was not erased")
            }
        }
    }
    Some(done)
}

/// Changes clax `aid`'s access at its store by `op`, then writes the
/// instance's own rows and audit from the store's answer with `write` (in
/// one transaction, taking the answered record, `Store::answered`), then
/// confirms the record's version to the store; on a task of its own, so a
/// request that gives up still sees it through. A confirmation that fails
/// is sent again by the store (see the module docs).
///
/// The clax's lock (`AppState::access_changes`) is held from the call to
/// the write, so this process writes a clax's answers in the order its
/// store gave them. The Worker's instance is one object that awaits
/// between the two, and the lock serialises its changes the same way; an
/// answer that still lands out of order (another process, or a resend
/// that came between) is written by its version, as `Store::answered`
/// says.
///
/// Rule 4: the answer says whether the clax's site confirmed the change
/// ([`Changed::confirmed`]).
///
/// # Errors
/// The host's (`NotFound` for a missing or deleted clax) and `write`'s.
pub async fn change_access<T, F>(
    s: &AppState,
    aid: &ArtifactId,
    op: AccessOp,
    write: F,
) -> std::result::Result<Changed<T>, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&Store, Option<&Replica>) -> Result<T> + Send + 'static,
{
    let (s, aid) = (s.clone(), aid.clone());
    clax_rt::spawn(async move { changed(&s, &aid, op, write).await })
        .await
        .map_err(|_| ApiError::from(CoreError::TaskFailed))?
        .map_err(ApiError::from)
}

/// What [`change_access`] answers: `write`'s value, and whether the
/// clax's site confirmed the change. `confirmed` is false for a change
/// that took access away whose new generation the app object has not
/// kept yet (rule 4): the change is kept, and sent again until it is.
#[derive(Debug)]
pub struct Changed<T> {
    pub value: T,
    pub confirmed: bool,
}

async fn changed<T, F>(s: &AppState, aid: &ArtifactId, op: AccessOp, write: F) -> Result<Changed<T>>
where
    T: Send + 'static,
    F: FnOnce(&Store, Option<&Replica>) -> Result<T> + Send + 'static,
{
    changed_confirmed(&s.access_changes, &*s.access, &s.store, aid, op, write).await
}

pub(crate) async fn changed_in<T, F>(
    locks: &ArtifactLocks,
    host: &dyn AccessHost,
    store: &Arc<Store>,
    aid: &ArtifactId,
    op: AccessOp,
    write: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Store, Option<&Replica>) -> Result<T> + Send + 'static,
{
    Ok(changed_confirmed(locks, host, store, aid, op, write)
        .await?
        .value)
}

pub(crate) async fn changed_confirmed<T, F>(
    locks: &ArtifactLocks,
    host: &dyn AccessHost,
    store: &Arc<Store>,
    aid: &ArtifactId,
    op: AccessOp,
    write: F,
) -> Result<Changed<T>>
where
    T: Send + 'static,
    F: FnOnce(&Store, Option<&Replica>) -> Result<T> + Send + 'static,
{
    let _held = locks.lock(aid).await;
    let reply = host.call(aid, op).await?;
    let confirmed = reply.unconfirmed.is_none();
    let replica = reply.replica.as_ref().map(Replica::try_from).transpose()?;
    let version = replica.as_ref().map(|r| r.version);
    let out = store.call(move |st| write(st, replica.as_ref())).await?;
    if let Some(version) = version
        && let Err(e) = host.call(aid, AccessOp::Confirmed { version }).await
    {
        tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's record was not confirmed to its shell");
    }
    Ok(Changed {
        value: out,
        confirmed,
    })
}

/// Adds at their shell objects up to `limit` shares a GitHub login waited
/// on, of claxen whose record moved, now that someone signed in with the
/// login (`Store::shares_to_bind`), binding each in the instance's rows
/// from the answer; logs each that fails. How many it bound. A sign-in
/// runs it, and the daemon as it starts.
pub async fn bind_shares(s: &AppState, limit: usize) -> usize {
    // On a task of its own: the host's calls are not `Send` on the Worker.
    let s = s.clone();
    clax_rt::spawn(async move { bind_in(&s.access_changes, &*s.access, &s.store, limit).await })
        .await
        .unwrap_or(0)
}

async fn bind_in(
    locks: &ArtifactLocks,
    host: &dyn AccessHost,
    store: &Arc<Store>,
    limit: usize,
) -> usize {
    let binds = match store.call(move |st| st.shares_to_bind(limit)).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "the shares to bind were not read");
            return 0;
        }
    };
    let mut done = 0;
    for b in binds {
        let Ok(aid) = ArtifactId::parse(&b.artifact_id) else {
            continue;
        };
        let op = AccessOp::Share {
            person: b.person.clone(),
            access: b.access.as_str().to_string(),
        };
        match changed_in(locks, host, store, &aid, op, move |st, r| {
            st.bind_share_answered(&b, r)
        })
        .await
        {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a share a login waited on was not bound")
            }
        }
    }
    done
}

/// Moves, at their shell objects, the shares a claim of `cookie` for the
/// owner moves from one person to another (`Store::shares_to_fold`),
/// before the claim folds the rest in the instance's rows: each the
/// share with the person it moves to, then the one it leaves removed.
///
/// # Errors
/// The first that fails: the claim is not made, and a claim made again
/// moves what is left.
pub async fn fold_shares(s: &AppState, cookie: &str) -> Result<()> {
    // On a task of its own: the host's calls are not `Send` on the Worker.
    let (s, cookie) = (s.clone(), cookie.to_string());
    clax_rt::spawn(async move { fold_in(&s.access_changes, &*s.access, &s.store, &cookie).await })
        .await
        .map_err(|_| CoreError::TaskFailed)?
}

async fn fold_in(
    locks: &ArtifactLocks,
    host: &dyn AccessHost,
    store: &Arc<Store>,
    cookie: &str,
) -> Result<()> {
    let cookie = cookie.to_string();
    let folds = store.call(move |st| st.shares_to_fold(&cookie)).await?;
    for f in folds {
        let aid = ArtifactId::parse(&f.share.artifact_id)?;
        let op = AccessOp::Share {
            person: f.into.clone(),
            access: f.access.as_str().to_string(),
        };
        let fold = f.clone();
        changed_in(locks, host, store, &aid, op, move |st, r| {
            st.fold_share_answered(&fold, true, r)
        })
        .await?;
        let Some(person) = f.share.person.clone() else {
            continue;
        };
        changed_in(
            locks,
            host,
            store,
            &aid,
            AccessOp::Unshare { person },
            move |st, r| st.fold_share_answered(&f, false, r),
        )
        .await?;
    }
    Ok(())
}

/// Takes, for up to `limit` moved claxen after `after` (by ID), what each
/// one's store owes the instance and the instance's rows lack (a change
/// its store answered before the daemon stopped, unwritten), confirming
/// it. The next clax to start from, `None` after the last. The daemon runs
/// it over every clax as it starts: one store opened and read per clax.
pub async fn reconcile(s: &AppState, after: Option<String>, limit: usize) -> Option<String> {
    let ids = match s
        .store
        .call(move |st| st.access_moved_after(after.as_deref(), limit))
        .await
    {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!(error = %e, "the moved claxen were not read");
            return None;
        }
    };
    for aid in &ids {
        let _held = s.access_changes.lock(aid).await;
        let out = match s.access.call(aid, AccessOp::Owed).await {
            Ok(AccessReply {
                replica: Some(r), ..
            }) => match take_replica(s, aid, &r).await {
                Ok(_) => {
                    let version = r.version;
                    s.access
                        .call(aid, AccessOp::Confirmed { version })
                        .await
                        .map(drop)
                }
                Err(e) => Err(e),
            },
            Ok(_) | Err(CoreError::NotFound) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = out {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's record was not taken from its shell");
        }
    }
    (ids.len() == limit)
        .then(|| ids.last().map(|a| a.as_str().to_string()))
        .flatten()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::audit::AuditCtx;
    use serde_json::json;
    use std::sync::Mutex;

    /// A store with one artifact, and the owner's public ID (someone to
    /// share it with).
    fn store() -> (tempfile::TempDir, Arc<Store>, ArtifactId, String) {
        let dir = tempfile::tempdir().unwrap();
        let st = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        let req = serde_json::from_value(json!({"contract": "clax@1.0", "title": "Plan",
            "files": {"index.html": {"content": "<main></main>", "encoding": "utf8"}}}))
        .unwrap();
        let (a, _) = st
            .create_artifact(
                &AuditCtx::DAEMON,
                clax_core::publish::validate(req).unwrap(),
                None,
            )
            .unwrap();
        let owner = st.owner_viewer(false).unwrap().public_id;
        (dir, st, ArtifactId::parse(&a.id).unwrap(), owner)
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Crash {
        /// The import never lands.
        Before,
        /// The import lands, then the process stops before the move is
        /// marked.
        After,
        /// The import lands, and the clax is deleted meanwhile.
        DeletedAfter,
    }

    /// [`LocalAccess`], stopping a move at `crash` once.
    struct Crashing {
        inner: LocalAccess,
        store: Arc<Store>,
        crash: Mutex<Option<Crash>>,
    }

    #[async_trait::async_trait]
    impl AccessHost for Crashing {
        async fn call(&self, aid: &ArtifactId, op: AccessOp) -> Result<AccessReply> {
            let import = matches!(op, AccessOp::Import { .. });
            let crash = if import {
                self.crash.lock().unwrap().take()
            } else {
                None
            };
            if crash == Some(Crash::Before) {
                return Err(CoreError::Io(std::io::Error::other("stopped")));
            }
            let reply = self.inner.call(aid, op).await?;
            match crash {
                Some(Crash::After) => Err(CoreError::Io(std::io::Error::other("stopped"))),
                Some(Crash::DeletedAfter) => {
                    self.store.delete_artifact(&AuditCtx::DAEMON, aid)?;
                    Ok(reply)
                }
                _ => Ok(reply),
            }
        }

        async fn erase(&self, aid: &ArtifactId) -> Result<()> {
            self.inner.erase(aid).await
        }
    }

    fn crashing(st: &Arc<Store>, crash: Crash) -> MovingAccess<Crashing> {
        MovingAccess::new(
            Crashing {
                inner: LocalAccess::of(st),
                store: st.clone(),
                crash: Mutex::new(Some(crash)),
            },
            st.clone(),
            true,
        )
    }

    /// The record the clax's store holds, read alone.
    async fn held(host: &dyn AccessHost, aid: &ArtifactId) -> Result<Replica> {
        let r = host.call(aid, AccessOp::Record).await?.replica.unwrap();
        Replica::try_from(&r)
    }

    /// A state of the instance's store a pass could see: what it owes.
    fn due(st: &Store) -> (usize, usize) {
        let d = st.access_due(100).unwrap();
        (d.moves.len(), d.erases.len())
    }

    #[tokio::test]
    async fn a_move_stopped_before_its_import_is_made_again_from_the_rows() {
        let (_d, st, aid, _) = store();
        let host = crashing(&st, Crash::Before);
        assert!(host.call(&aid, AccessOp::Owed).await.is_err());
        assert!(!st.access_state(&aid).unwrap().moved);
        assert!(!st.home().access_path(&aid).exists(), "no store was made");
        assert_eq!(due(&st), (1, 0), "a pass owes the move");
        st.set_general_access_for_test(
            &AuditCtx::DAEMON,
            aid.as_str(),
            Some(LinkAccess::Viewer),
            None,
        )
        .unwrap();
        host.call(&aid, AccessOp::Owed).await.unwrap();
        assert!(st.access_state(&aid).unwrap().moved);
        assert_eq!(
            held(&host, &aid).await.unwrap().record.link,
            Some(LinkAccess::Viewer)
        );
        assert_eq!(due(&st), (0, 0), "every clax moved");
    }

    #[tokio::test]
    async fn an_import_made_again_after_a_stop_takes_the_rows_again() {
        let (_d, st, aid, _) = store();
        let host = crashing(&st, Crash::After);
        assert!(host.call(&aid, AccessOp::Owed).await.is_err());
        assert!(st.home().access_path(&aid).exists(), "the import landed");
        assert!(!st.access_state(&aid).unwrap().moved);
        st.set_site_open_to_world_for_test(&aid, true).unwrap();
        host.call(&aid, AccessOp::Owed).await.unwrap();
        let r = held(&host, &aid).await.unwrap();
        assert!(r.record.world, "the second import overwrote the first");
        assert_eq!(r.version, 1);
    }

    #[tokio::test]
    async fn a_clax_deleted_while_its_move_was_stopped_has_its_store_erased_by_the_pass() {
        let (_d, st, aid, _) = store();
        let host = crashing(&st, Crash::After);
        assert!(host.call(&aid, AccessOp::Owed).await.is_err());
        st.delete_artifact(&AuditCtx::DAEMON, &aid).unwrap();
        assert_eq!(due(&st), (0, 1), "its store is owed its erase");
        let erases = st.access_due(100).unwrap().erases;
        for id in &erases {
            host.erase(id).await.unwrap();
        }
        assert!(!st.home().access_path(&aid).exists());
        assert_eq!(due(&st), (0, 0));
    }

    #[tokio::test]
    async fn a_clax_deleted_during_its_move_is_not_found_and_keeps_no_store() {
        let (_d, st, aid, _) = store();
        let host = crashing(&st, Crash::DeletedAfter);
        assert!(matches!(
            host.call(&aid, AccessOp::Owed).await,
            Err(CoreError::NotFound)
        ));
        assert!(!st.home().access_path(&aid).exists());
        assert_eq!(due(&st), (0, 0), "nothing is owed: the erase was made");
    }

    #[tokio::test]
    async fn a_moved_clax_deleted_later_is_erased_by_the_pass() {
        let (_d, st, aid, _) = store();
        let host = MovingAccess::new(LocalAccess::of(&st), st.clone(), true);
        host.call(&aid, AccessOp::Owed).await.unwrap();
        st.delete_artifact(&AuditCtx::DAEMON, &aid).unwrap();
        assert_eq!(due(&st), (0, 1));
        host.erase(&aid).await.unwrap();
        assert!(!st.home().access_path(&aid).exists());
        assert_eq!(due(&st), (0, 0));
    }

    /// A change whose answer the instance never wrote (the process stopped
    /// between the two): the store answers the record again until the
    /// instance confirms it, and the rows take it.
    #[tokio::test]
    async fn a_change_the_instance_did_not_write_is_answered_again_until_confirmed() {
        let (_d, st, aid, owner) = store();
        let host = MovingAccess::new(LocalAccess::of(&st), st.clone(), true);
        let share = AccessOp::Share {
            person: owner.clone(),
            access: "editor".into(),
        };
        let lost = host.call(&aid, share).await.unwrap().replica.unwrap();
        assert!(
            st.clax_access(aid.as_str())
                .unwrap()
                .unwrap()
                .shares
                .is_empty()
        );
        let again = host
            .call(&aid, AccessOp::Owed)
            .await
            .unwrap()
            .replica
            .unwrap();
        assert_eq!(again, lost);
        assert!(
            st.take_access_replica(&Replica::try_from(&again).unwrap())
                .unwrap()
        );
        let shares = st.clax_access(aid.as_str()).unwrap().unwrap().shares;
        assert_eq!(
            (shares[0].public_id.as_str(), shares[0].access),
            (owner.as_str(), ShareAccess::Editor)
        );
        assert!(
            !st.take_access_replica(&Replica::try_from(&again).unwrap())
                .unwrap(),
            "only a larger version"
        );
        host.call(
            &aid,
            AccessOp::Confirmed {
                version: again.version,
            },
        )
        .await
        .unwrap();
        let owed = host.call(&aid, AccessOp::Owed).await.unwrap();
        assert_eq!(owed.replica, None, "confirmed: nothing is owed");
        // The next change answers the record, and a route's write takes it
        // with its own rows and audit.
        let off = host
            .call(
                &aid,
                AccessOp::Unshare {
                    person: owner.clone(),
                },
            )
            .await
            .unwrap();
        let r = Replica::try_from(off.replica.as_ref().unwrap()).unwrap();
        assert!(r.version > again.version);
        let share = st.artifact_shares(aid.as_str()).unwrap().remove(0);
        st.unshare_artifact_answered(&AuditCtx::DAEMON, aid.as_str(), &share, Some(&r))
            .unwrap();
        assert_eq!(st.access_state(&aid).unwrap().version, r.version);
        assert!(
            st.clax_access(aid.as_str())
                .unwrap()
                .unwrap()
                .shares
                .is_empty()
        );
    }

    /// The instance's store with clax `aid` moved (its import's record
    /// taken and confirmed by the move), and a host over it.
    async fn moved(st: &Arc<Store>, aid: &ArtifactId) -> MovingAccess<LocalAccess> {
        let host = MovingAccess::new(LocalAccess::of(st), st.clone(), true);
        host.ensure_moved(aid).await.unwrap();
        host
    }

    /// Two changes the store answered in turn: a share (`a`), then the
    /// link (`b`).
    async fn two_changes(
        host: &dyn AccessHost,
        aid: &ArtifactId,
        person: &str,
    ) -> (Replica, Replica) {
        let a = host
            .call(
                aid,
                AccessOp::Share {
                    person: person.into(),
                    access: "editor".into(),
                },
            )
            .await
            .unwrap();
        let b = host
            .call(
                aid,
                AccessOp::General {
                    link: Some("viewer".into()),
                    listed: false,
                },
            )
            .await
            .unwrap();
        let r = |x: AccessReply| Replica::try_from(&x.replica.unwrap()).unwrap();
        (r(a), r(b))
    }

    fn write_a(st: &Store, aid: &ArtifactId, person: &str, r: &Replica) -> Result<()> {
        let to = clax_store::shares::ShareTo::Person(person.into());
        st.share_artifact_answered(
            &AuditCtx::DAEMON,
            aid.as_str(),
            &to,
            ShareAccess::Editor,
            None,
            Some(r),
        )
        .map(drop)
    }

    fn write_b(st: &Store, aid: &ArtifactId, r: &Replica) -> Result<()> {
        st.set_general_access_answered(
            &AuditCtx::DAEMON,
            aid.as_str(),
            Some(LinkAccess::Viewer),
            None,
            Some(r),
        )
        .map(drop)
    }

    /// The rows of `aid`'s access: its shares, its link, and the version.
    fn rows(st: &Store, aid: &ArtifactId) -> (Vec<(String, ShareAccess)>, Option<LinkAccess>, u64) {
        let shares = (st.clax_access(aid.as_str()).unwrap().unwrap().shares.iter())
            .map(|s| (s.public_id.clone(), s.access))
            .collect();
        let link = st.link_access(aid.as_str()).unwrap();
        (shares, link, st.access_state(aid).unwrap().version)
    }

    /// How many audit events record each of a share set, a link change and
    /// a record taken from the shell object.
    fn audited(st: &Store) -> (usize, usize, usize) {
        let rows = st.events_after(0, 1000).unwrap();
        let n = |needle: &str| rows.iter().filter(|r| r.body.contains(needle)).count();
        (
            n("\"op\":\"set\""),
            n("\"link_access\""),
            n("\"access_record\""),
        )
    }

    #[tokio::test]
    async fn answers_written_in_their_order_write_each_change_alone() {
        let (_d, st, aid, owner) = store();
        let host = moved(&st, &aid).await;
        let (a, b) = two_changes(&host, &aid, &owner).await;
        assert_eq!(b.version, a.version + 1);
        let before = audited(&st);
        write_a(&st, &aid, &owner, &a).unwrap();
        write_b(&st, &aid, &b).unwrap();
        assert_eq!(
            rows(&st, &aid),
            (
                vec![(owner.clone(), ShareAccess::Editor)],
                Some(LinkAccess::Viewer),
                b.version
            )
        );
        let after = audited(&st);
        assert_eq!(
            (after.0 - before.0, after.1 - before.1, after.2 - before.2),
            (1, 1, 0)
        );
    }

    /// The later change's answer is written first: it takes the whole
    /// record (which holds the earlier change), and the earlier one's write
    /// then succeeds with its audit alone, its rows left as they are.
    #[tokio::test]
    async fn answers_written_out_of_order_lose_no_change() {
        let (_d, st, aid, owner) = store();
        let host = moved(&st, &aid).await;
        let (a, b) = two_changes(&host, &aid, &owner).await;
        let before = audited(&st);
        write_b(&st, &aid, &b).unwrap();
        write_a(&st, &aid, &owner, &a).unwrap();
        assert_eq!(
            rows(&st, &aid),
            (
                vec![(owner.clone(), ShareAccess::Editor)],
                Some(LinkAccess::Viewer),
                b.version
            )
        );
        let after = audited(&st);
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (1, 1),
            "each route's change is audited once"
        );
    }

    /// An answer the rows took already (the store sent its record again
    /// first): the route's write succeeds, audits its change once, and
    /// leaves the rows; writing it again does the same.
    #[tokio::test]
    async fn an_answer_the_rows_hold_already_is_audited_and_changes_nothing() {
        let (_d, st, aid, owner) = store();
        let host = moved(&st, &aid).await;
        let (a, _) = two_changes(&host, &aid, &owner).await;
        let before = audited(&st);
        assert!(st.take_access_replica(&a).unwrap());
        let taken = rows(&st, &aid);
        assert_eq!(
            taken,
            (vec![(owner.clone(), ShareAccess::Editor)], None, a.version)
        );
        write_a(&st, &aid, &owner, &a).unwrap();
        assert_eq!(rows(&st, &aid), taken);
        let after = audited(&st);
        assert_eq!(
            (after.0 - before.0, after.2 - before.2),
            (1, 1),
            "the route's change once, and the record taken once"
        );
        write_a(&st, &aid, &owner, &a).unwrap();
        assert_eq!(rows(&st, &aid), taken);
    }

    /// Two routes changing one clax at once write their answers in the
    /// order the store gave them (`AppState::access_changes`).
    #[tokio::test]
    async fn a_clax_s_changes_are_written_in_the_order_its_store_answered() {
        let (_d, st, aid, owner) = store();
        let host = moved(&st, &aid).await;
        let locks = ArtifactLocks::default();
        let mut order = Vec::new();
        let share = AccessOp::Share {
            person: owner.clone(),
            access: "editor".into(),
        };
        let link = AccessOp::General {
            link: Some("viewer".into()),
            listed: false,
        };
        let (id, who) = (aid.clone(), owner.clone());
        let id2 = aid.clone();
        let (one, two) = tokio::join!(
            changed_in(&locks, &host, &st, &aid, share, move |st, r| {
                let r = r.unwrap();
                write_a(st, &id, &who, r).map(|()| r.version)
            }),
            changed_in(&locks, &host, &st, &aid, link, move |st, r| {
                let r = r.unwrap();
                write_b(st, &id2, r).map(|()| r.version)
            }),
        );
        order.push(one.unwrap());
        order.push(two.unwrap());
        assert_eq!(rows(&st, &aid).0, vec![(owner, ShareAccess::Editor)]);
        assert_eq!(rows(&st, &aid).1, Some(LinkAccess::Viewer));
        assert_eq!(rows(&st, &aid).2, *order.iter().max().unwrap());
    }

    /// A share a login waited on, of a clax whose record moved, stays
    /// waiting at the login's sign-in, and binds once its store took it.
    #[tokio::test]
    async fn a_waiting_share_of_a_moved_clax_binds_through_its_store() {
        let (_d, st, aid, _) = store();
        st.hosted_setup(&AuditCtx::DAEMON, "Ada").unwrap();
        let host = moved(&st, &aid).await;
        let login = clax_store::shares::ShareTo::GitHub("mia".into());
        st.share_artifact_pending(
            &AuditCtx::DAEMON,
            aid.as_str(),
            &login,
            ShareAccess::Commenter,
            None,
        )
        .unwrap();
        let mia = clax_store::github::GitHubUser {
            id: 9,
            login: "Mia".into(),
            name: None,
            avatar_url: None,
        };
        let (signed, _) = st.github_sign_in(&AuditCtx::DAEMON, &mia, false).unwrap();
        let mia = signed.who.viewer.public_id;
        assert!(rows(&st, &aid).0.is_empty(), "it waits for its store");
        let locks = ArtifactLocks::default();
        assert_eq!(bind_in(&locks, &host, &st, 10).await, 1);
        let want = vec![(mia.clone(), ShareAccess::Commenter)];
        assert_eq!(rows(&st, &aid).0, want);
        assert_eq!(held(&host, &aid).await.unwrap().record.shares, want);
        assert_eq!(rows(&st, &aid).2, held(&host, &aid).await.unwrap().version);
        assert_eq!(
            st.artifact_shares(aid.as_str()).unwrap().len(),
            1,
            "no share waits"
        );
        assert_eq!(
            bind_in(&locks, &host, &st, 10).await,
            0,
            "nothing is left to bind"
        );
        // A share with a person is not the instance's alone.
        let person = clax_store::shares::ShareTo::Person(mia);
        assert!(matches!(
            st.share_artifact_pending(
                &AuditCtx::DAEMON,
                aid.as_str(),
                &person,
                ShareAccess::Viewer,
                None
            ),
            Err(CoreError::Invalid {
                code: "invalid_args",
                ..
            })
        ));
        let share = st.artifact_shares(aid.as_str()).unwrap().remove(0);
        assert!(matches!(
            st.unshare_artifact_pending(&AuditCtx::DAEMON, aid.as_str(), &share.id),
            Err(CoreError::Invalid {
                code: "invalid_args",
                ..
            })
        ));
    }

    /// A claim that folds the owner's row into a browser's moves the
    /// owner's shares at their stores before it folds the rows.
    #[tokio::test]
    async fn a_claim_moves_the_shares_of_moved_claxen_through_their_stores() {
        let (_d, st, aid, owner) = store();
        let host = moved(&st, &aid).await;
        let (a, _) = two_changes(&host, &aid, &owner).await;
        write_a(&st, &aid, &owner, &a).unwrap();
        let cookie = clax_core::new_ulid();
        let browser = st.mint_viewer(&cookie, true).unwrap().public_id;
        let locks = ArtifactLocks::default();
        fold_in(&locks, &host, &st, &cookie).await.unwrap();
        let want = vec![(browser.clone(), ShareAccess::Editor)];
        assert_eq!(held(&host, &aid).await.unwrap().record.shares, want);
        assert_eq!(rows(&st, &aid).0, want, "the rows took both changes");
        assert!(matches!(
            st.claim_for_owner(clax_core::audit::Via::Shell, &cookie)
                .unwrap(),
            clax_store::viewers::Claim::Adopted { .. }
        ));
        assert_eq!(rows(&st, &aid).0, want);
        assert_eq!(rows(&st, &aid).2, held(&host, &aid).await.unwrap().version);
    }

    #[tokio::test]
    async fn a_pass_moves_every_clax_and_then_owes_nothing() {
        let (_d, st, aid, _) = store();
        let host = MovingAccess::new(LocalAccess::of(&st), st.clone(), true);
        assert_eq!(due(&st), (1, 0));
        let owed = host.call(&aid, AccessOp::Owed).await.unwrap();
        assert_eq!(owed.replica, None, "the move took the import's record");
        assert_eq!(due(&st), (0, 0));
    }

    /// A move takes the record its import made and confirms it: the store
    /// owes the instance nothing after it, and the instance's rows hold its
    /// version.
    #[tokio::test]
    async fn a_move_leaves_its_store_owing_the_instance_nothing() {
        let (_d, st, aid, _) = store();
        let host = MovingAccess::new(LocalAccess::of(&st), st.clone(), true);
        host.ensure_moved(&aid).await.unwrap();
        let held = held(&host, &aid).await.unwrap();
        assert_eq!(held.version, 1);
        assert_eq!(
            st.access_state(&aid).unwrap().version,
            1,
            "the instance's rows hold the import's version"
        );
        let path = st.home().access_path(&aid);
        let shell = ShellAccess::open(&path).unwrap();
        assert_eq!(
            shell.owed().unwrap().instance,
            None,
            "nothing for a shell object's alarm to send the instance"
        );
    }

    /// [`crate::app_access::AppSites`], whose deliveries fail while
    /// `down` is set (a lost message), and which counts them.
    struct Flaky {
        apps: Arc<crate::app_access::AppSites>,
        down: std::sync::atomic::AtomicBool,
        delivered: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl AppLink for Flaky {
        async fn deliver(&self, aid: &ArtifactId, msgs: Vec<ToApp>) -> Result<Vec<ToShell>> {
            use std::sync::atomic::Ordering;
            if self.down.load(Ordering::SeqCst) {
                return Err(CoreError::Io(std::io::Error::other("lost")));
            }
            self.delivered.fetch_add(1, Ordering::SeqCst);
            self.apps.deliver(aid, msgs).await
        }

        async fn erase(&self, aid: &ArtifactId) -> Result<()> {
            self.apps.erase(aid)
        }
    }

    fn flaky(st: &Arc<Store>) -> (Arc<Flaky>, MovingAccess<LocalAccess>) {
        let now = now_of(st);
        let apps = local_apps(st);
        let link = Arc::new(Flaky {
            apps,
            down: false.into(),
            delivered: 0.into(),
        });
        let local = LocalAccess::new(st.home().clone(), link.clone(), now);
        (link, MovingAccess::new(local, st.clone(), true))
    }

    /// The generation clax `aid`'s app object keeps.
    fn app_generation(link: &Flaky, aid: &ArtifactId) -> Option<u64> {
        link.apps
            .with(aid, |o, _| o.facts().current.as_ref().map(|g| g.generation))
            .unwrap()
    }

    /// Rule 4 on a local daemon: a change that takes access away is
    /// answered as confirmed once the app object kept its generation; a
    /// lost delivery answers it as kept and not confirmed, and the resend
    /// (the store's owed sends) delivers it.
    #[tokio::test]
    async fn a_change_that_takes_access_away_waits_for_the_app_object_or_says_it_has_not() {
        use std::sync::atomic::Ordering;
        let (_d, st, aid, owner) = store();
        let (link, host) = flaky(&st);
        let share = AccessOp::Share {
            person: owner.clone(),
            access: "viewer".into(),
        };
        let r = host.call(&aid, share).await.unwrap();
        assert_eq!(r.unconfirmed, None, "a share takes nothing away");
        let first = app_generation(&link, &aid).expect("the import's generation");
        let off = AccessOp::Unshare {
            person: owner.clone(),
        };
        let r = host.call(&aid, off).await.unwrap();
        assert_eq!(r.unconfirmed, None, "confirmed by the app object");
        assert_eq!(app_generation(&link, &aid), Some(first + 1));
        // A delivery lost: the change is kept and not confirmed by the site.
        link.down.store(true, Ordering::SeqCst);
        let world = host
            .call(&aid, AccessOp::World { open: true })
            .await
            .unwrap();
        let close = host
            .call(&aid, AccessOp::World { open: false })
            .await
            .unwrap();
        assert_eq!(world.unconfirmed, None, "opening takes nothing away");
        assert_eq!(close.unconfirmed, Some(first + 3));
        // A route's change says so too.
        let locks = ArtifactLocks::default();
        let on = AccessOp::World { open: true };
        let changed = changed_confirmed(&locks, &host, &st, &aid, on, |_, _| Ok(()))
            .await
            .unwrap();
        assert!(changed.confirmed, "opening takes nothing away");
        let off = AccessOp::World { open: false };
        let changed = changed_confirmed(&locks, &host, &st, &aid, off, |_, _| Ok(()))
            .await
            .unwrap();
        assert!(!changed.confirmed, "kept, not confirmed by the site");
        assert_eq!(app_generation(&link, &aid), Some(first + 1));
        link.down.store(false, Ordering::SeqCst);
        host.call(&aid, AccessOp::Owed).await.unwrap();
        assert_eq!(app_generation(&link, &aid), Some(first + 5));
        let before = link.delivered.load(Ordering::SeqCst);
        host.call(&aid, AccessOp::Owed).await.unwrap();
        assert_eq!(
            link.delivered.load(Ordering::SeqCst),
            before,
            "confirmed: nothing is owed"
        );
    }

    /// Rule 3 on a local daemon: an app object whose storage was erased
    /// ignores a generation sent to it, asks for the current one, and takes
    /// only that answer, with the sessions that ended; a generation sent
    /// twice, or a smaller one, changes nothing.
    #[tokio::test]
    async fn an_erased_app_object_asks_for_the_generation_and_repeats_change_nothing() {
        let (_d, st, aid, owner) = store();
        let (link, host) = flaky(&st);
        host.call(&aid, AccessOp::Owed).await.unwrap();
        let g = app_generation(&link, &aid).unwrap();
        let key = key_hex(&st.access_ticket_key().unwrap().verifying_key());
        let ended = AccessOp::SessionEnded {
            session: "bs_1".into(),
            at: st.now_utc().timestamp(),
            instance_key: key,
        };
        host.call(&aid, ended).await.unwrap();
        let path = st.home().artifact_dir(&aid).join("app-access.json");
        let kept = std::fs::read(&path).unwrap();
        // Erased: its file and its memory.
        std::fs::remove_file(&path).unwrap();
        link.apps.forget_memory();
        assert_eq!(app_generation(&link, &aid), None);
        let off = AccessOp::Share {
            person: owner.clone(),
            access: "viewer".into(),
        };
        host.call(&aid, off).await.unwrap();
        let r = host
            .call(&aid, AccessOp::Unshare { person: owner })
            .await
            .unwrap();
        assert_eq!(r.unconfirmed, None, "its own question answered and kept");
        assert_eq!(app_generation(&link, &aid), Some(g + 1));
        let facts = link.apps.with(&aid, |o, _| o.facts().clone()).unwrap();
        assert!(
            facts.ended.contains_key("bs_1"),
            "the ended session with it"
        );
        // The same messages again, and an older generation: nothing changes.
        let old: clax_core::access::app::StoredFacts = serde_json::from_slice(&kept).unwrap();
        let again = vec![
            ToApp::Generation(old.current.clone().unwrap()),
            ToApp::Generation(facts.current.clone().unwrap()),
        ];
        let back = link.apps.deliver(&aid, again).await.unwrap();
        assert!(
            back.iter()
                .all(|m| *m == ToShell::GenerationKept { generation: g + 1 }),
            "{back:?}"
        );
        assert_eq!(
            link.apps.with(&aid, |o, _| o.facts().clone()).unwrap(),
            facts
        );
        // An erase takes the app object's facts with the store.
        host.erase(&aid).await.unwrap();
        assert!(!path.exists());
    }
}
