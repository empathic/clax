//! How a clax's shell object and its app object reach each other (the
//! access design of 2026-12-17, rules 3, 4, 7 and 11): the messages of
//! `clax_core::access::messages`, carried by the deployment.
//!
//! - **Shell to app.** What a shell object's operation owes its app object
//!   (a generation, the sessions that ended) is delivered through an
//!   [`AppLink`], whose answer is the app object's [`ToShell`] messages;
//!   the shell object takes those (`ShellAccess::app_message`), and what
//!   that owes the app object (the answer to its question for the
//!   generation) is delivered again, at most [`ROUNDS`] times
//!   ([`settle`]). A call never calls back: each side answers in its
//!   reply, so neither waits on a call that waits on it.
//! - **App to shell.** What an app object asks of its own (rule 3's
//!   question, rule 11's renewals) goes to its shell object as
//!   `AccessOp::App`, whose reply carries the shell object's answers.
//! - **Resends.** Whatever is not confirmed stays owed in the shell
//!   object's store (`ShellAccess::owed`) and is delivered again: from the
//!   Worker shell object's alarm, and on a local daemon from the
//!   reconciliation at its start (delivery there is in process, and
//!   fails only with the process).
//!
//! An app object keeps its [`StoredFacts`] in storage of its own before it
//! answers ([`FactsStore`]): on the Worker in the clax's artifact object,
//! on a local daemon a file per clax in the home ([`FileFacts`]). The app
//! objects a server holds are its [`AppSites`], which decides its site's
//! requests and sockets.
//!
//! # The alarm
//!
//! The sockets a server holds open on its sites are registered with its
//! [`AppSites`] ([`AppSites::hold_socket`]), each with the attachment it
//! lives by. [`AppSites::ring`] runs each app object's alarm when it is
//! due (`AppObject::next_alarm`): it forgets the ended sessions past the
//! hard limit, asks again what went unanswered, and, when a registered
//! socket's session expired or its pass passed the hard limit, tells the
//! clax's change hooks, which check its sockets again and close those
//! refused. A server runs it from its sweep (`AppState::sweep`: the
//! daemon's loop, on the clock its tests move, and the Worker's alarm,
//! which `AppState::next_sweep_in` sets by [`AppSites::next_alarm_in`]).

use crate::access_host::{AccessHost, AccessOp};
use clax_core::access::app::{
    AppObject, Authority, Decision, Refusal, Request, SocketAction, SocketAttachment, SocketState,
    Step, StoredFacts,
};
use clax_core::access::messages::{Renewed, ToApp, ToShell};
use clax_core::{ArtifactId, Result};

/// The most deliveries one operation makes to its app object: a
/// generation, the app object's question if it holds none, the answer, and
/// one more for a generation raised meanwhile. What is left is owed.
pub const ROUNDS: usize = 4;

/// The current time, Unix seconds.
pub type Now = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

/// Delivers a shell object's messages to the app object of the same clax,
/// and answers what it says back.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait AppLink: Send + Sync {
    async fn deliver(&self, aid: &ArtifactId, msgs: Vec<ToApp>) -> Result<Vec<ToShell>>;

    /// Erases what clax `aid`'s app object keeps, where the link holds it
    /// (a local daemon's); the Worker's goes with the clax's artifact
    /// object.
    async fn erase(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }
}

/// Delivers `out` to `aid`'s app object through `link`, hands each answer
/// to `shell` (the shell object taking the app object's messages, which
/// answers what it owes the app object back), and delivers that again,
/// until nothing is owed or [`ROUNDS`] deliveries were made.
///
/// # Errors
/// The link's: what was not delivered stays owed.
pub async fn settle<F, Fut>(
    link: &dyn AppLink,
    aid: &ArtifactId,
    mut out: Vec<ToApp>,
    mut shell: F,
) -> Result<()>
where
    F: FnMut(Vec<ToShell>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<ToApp>>>,
{
    for _ in 0..ROUNDS {
        if out.is_empty() {
            return Ok(());
        }
        let back = link.deliver(aid, out).await?;
        if back.is_empty() {
            return Ok(());
        }
        out = shell(back).await?;
    }
    Ok(())
}

/// `obj` takes each of `msgs` at `now`, with `sockets` open: one step of
/// all their writes, sends and socket actions, in order. The caller keeps
/// `obj.facts()` before it sends anything or answers.
pub fn take_all<S: Clone>(
    obj: &mut AppObject,
    msgs: Vec<ToApp>,
    sockets: &[(S, SocketAttachment)],
    now: i64,
) -> Step<S> {
    let mut all = Step::default();
    for msg in msgs {
        let step = obj.take(msg, sockets, now);
        all.writes.extend(step.writes);
        all.send.extend(step.send);
        all.sockets.extend(step.sockets);
        if step.renewed.is_some() {
            all.renewed = step.renewed;
        }
    }
    all
}

/// A random nonce for an app object's question for the generation.
pub fn nonce() -> u64 {
    u64::from_le_bytes(clax_core::secret::random_bytes::<8>())
}

/// Where an app object keeps its [`StoredFacts`]: on a local daemon a
/// file per clax ([`FileFacts`]), on the Worker the clax's artifact
/// object's storage. What is missing or does not parse is storage erased:
/// the app object asks for the generation again (rule 3).
pub trait FactsStore: Send + Sync {
    fn load(&self, aid: &ArtifactId) -> StoredFacts;
    /// # Errors
    /// The storage's.
    fn keep(&self, aid: &ArtifactId, facts: &StoredFacts) -> Result<()>;
    /// # Errors
    /// The storage's.
    fn erase(&self, aid: &ArtifactId) -> Result<()>;
}

/// A local daemon's facts: `artifacts/<ID>/app-access.json` in the home,
/// written whole (a new file renamed over the old).
#[cfg(not(target_arch = "wasm32"))]
pub struct FileFacts {
    pub home: clax_core::Home,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileFacts {
    /// Where clax `aid`'s app object keeps its facts.
    pub fn path(&self, aid: &ArtifactId) -> std::path::PathBuf {
        self.home.artifact_dir(aid).join("app-access.json")
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl FactsStore for FileFacts {
    fn load(&self, aid: &ArtifactId) -> StoredFacts {
        std::fs::read(self.path(aid))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn keep(&self, aid: &ArtifactId, facts: &StoredFacts) -> Result<()> {
        let path = self.path(aid);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec(facts).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn erase(&self, aid: &ArtifactId) -> Result<()> {
        match std::fs::remove_file(self.path(aid)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Facts in memory alone: what a server that keeps none starts with.
#[derive(Default)]
pub struct MemoryFacts(std::sync::Mutex<std::collections::HashMap<String, StoredFacts>>);

impl FactsStore for MemoryFacts {
    fn load(&self, aid: &ArtifactId) -> StoredFacts {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.get(aid.as_str()).cloned().unwrap_or_default()
    }

    fn keep(&self, aid: &ArtifactId, facts: &StoredFacts) -> Result<()> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.insert(aid.as_str().to_string(), facts.clone());
        Ok(())
    }

    fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(aid.as_str());
        Ok(())
    }
}

/// The app objects a server starts with: natively each clax's file in
/// `store`'s home; on the Worker in memory, until the clax's object
/// replaces them with its own.
pub fn default_sites(store: &std::sync::Arc<clax_store::Store>) -> std::sync::Arc<AppSites> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::access_host::local_apps(store)
    }
    #[cfg(target_arch = "wasm32")]
    {
        std::sync::Arc::new(AppSites::new(
            std::sync::Arc::new(MemoryFacts::default()),
            crate::access_host::now_of(store),
        ))
    }
}

/// Told the clax whose app object kept new facts, so its site's sockets
/// are checked again (rule 10).
pub type OnChange = std::sync::Arc<dyn Fn(&ArtifactId, bool) + Send + Sync>;

/// The app objects a server holds: on a local daemon every clax's, on the
/// Worker its artifact object's one. Each is woken from its facts at its
/// first use and kept in memory; what it keeps is written before anything
/// it decided is answered or sent. Delivery to it is in process and
/// synchronous, so on a local daemon nothing of it waits for an alarm.
pub struct AppSites {
    facts: std::sync::Arc<dyn FactsStore>,
    now: Now,
    objects: std::sync::Mutex<std::collections::HashMap<String, AppObject>>,
    on_change: std::sync::Mutex<Vec<OnChange>>,
    /// The sockets held open on each clax's site, by registration number,
    /// with the attachment each lives by ([`AppSites::hold_socket`]).
    sockets: std::sync::Mutex<Sockets>,
    next_socket: std::sync::atomic::AtomicU64,
    /// The renewals asked of each clax's shell object and not answered
    /// yet, each with the requests waiting on its answer (rule 11: one ask
    /// at a time for a pass and generation).
    asking: std::sync::Mutex<Asking>,
}

/// A renewal in flight: the clax and the ask.
type AskKey = (String, clax_core::access::app::RenewalKey);
/// What waits on each renewal in flight.
type Asking = std::collections::HashMap<AskKey, Vec<tokio::sync::oneshot::Sender<Option<Renewed>>>>;

/// The renewals one call to a shell object asks, registered as in flight
/// while it lives: each is answered to its waiters when the call is
/// ([`InFlight::answer`]), and with nothing when the call ends without an
/// answer (dropped, failed), so no waiter waits on an ask no one makes.
struct InFlight<'a> {
    sites: &'a AppSites,
    keys: Vec<AskKey>,
}

impl InFlight<'_> {
    /// Hands each waiter its renewal's answer in `answers`, or nothing.
    fn answer(mut self, answers: &[Renewed]) {
        let keys = std::mem::take(&mut self.keys);
        let mut asking = self.sites.asking.lock().unwrap_or_else(|e| e.into_inner());
        for key in keys {
            let answer = answers.iter().find(|r| r.key() == key.1);
            for w in asking.remove(&key).unwrap_or_default() {
                let _ = w.send(answer.cloned());
            }
        }
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut asking = self.sites.asking.lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.keys {
            // Their senders dropped: each waiter hears no answer.
            asking.remove(key);
        }
    }
}

type Sockets = std::collections::HashMap<String, std::collections::BTreeMap<u64, SocketAttachment>>;

/// A socket's place in its server's [`AppSites`]: the socket is registered
/// while this lives.
pub struct SocketHold {
    sites: std::sync::Weak<AppSites>,
    aid: String,
    n: u64,
}

impl SocketHold {
    /// The pass the socket lives by now: the one it was registered with,
    /// the renewal of it answered (rule 11), or a newer pass its browser
    /// presented since (rule 12, [`AppSites::newer_pass`]). `None` for a
    /// visitor's socket, or once its server is gone.
    pub fn pass(&self) -> Option<String> {
        let sites = self.sites.upgrade()?;
        let all = sites.sockets.lock().unwrap_or_else(|e| e.into_inner());
        all.get(&self.aid)?.get(&self.n)?.pass.clone()
    }
}

impl Drop for SocketHold {
    fn drop(&mut self) {
        if let Some(sites) = self.sites.upgrade() {
            let mut all = sites.sockets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(of) = all.get_mut(&self.aid) {
                of.remove(&self.n);
                if of.is_empty() {
                    all.remove(&self.aid);
                }
            }
        }
    }
}

/// What [`AppSites::decide`] answers a site request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Served {
    /// Serve it on this authority; `pass`, when there is one, is a renewed
    /// pass for the browser's cookie (rule 11).
    Serve {
        authority: Authority,
        pass: Option<String>,
    },
    Refuse(Refusal),
    /// A page load that needs a pass: by way of the instance's origin.
    Redirect,
}

impl AppSites {
    pub fn new(facts: std::sync::Arc<dyn FactsStore>, now: Now) -> AppSites {
        AppSites {
            facts,
            now,
            objects: std::sync::Mutex::default(),
            on_change: std::sync::Mutex::default(),
            sockets: std::sync::Mutex::default(),
            next_socket: std::sync::atomic::AtomicU64::new(0),
            asking: std::sync::Mutex::default(),
        }
    }

    /// Registers a socket open on clax `aid`'s site, living by `att`,
    /// while the hold lives: the alarm closes it when its session expires
    /// or its pass passes the hard limit ([`AppSites::ring`]).
    pub fn hold_socket(
        self: &std::sync::Arc<Self>,
        aid: &ArtifactId,
        att: SocketAttachment,
    ) -> SocketHold {
        let n = self
            .next_socket
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.sockets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(aid.as_str().to_string())
            .or_default()
            .insert(n, att);
        SocketHold {
            sites: std::sync::Arc::downgrade(self),
            aid: aid.as_str().to_string(),
            n,
        }
    }

    /// The sockets registered on clax `aid`'s site.
    fn sockets_of(&self, aid: &str) -> Vec<(u64, SocketAttachment)> {
        self.sockets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(aid)
            .map(|of| of.iter().map(|(n, a)| (*n, a.clone())).collect())
            .unwrap_or_default()
    }

    /// The registered sockets of clax `aid` that lived by pass `old` live
    /// by `new` from now on.
    fn renewed_sockets(&self, aid: &str, old: &str, new: &str) {
        let mut all = self.sockets.lock().unwrap_or_else(|e| e.into_inner());
        for att in all.get_mut(aid).into_iter().flat_map(|of| of.values_mut()) {
            if att.pass.as_deref() == Some(old) {
                att.pass = Some(new.to_owned());
            }
        }
    }

    /// Rule 12: pass `new`, which a browser presents on clax `aid`'s site,
    /// is taken by each socket registered there that takes it
    /// (`AppObject::socket_newer_pass`: a pass of the socket's own session,
    /// or a link pass for a link pass's socket, no older than the one it
    /// lives by, and served now); each lives by it from now on, its alarm
    /// and its checks included. How many took it. A socket whose pass
    /// changed while this was judged (a renewal answered meanwhile) keeps
    /// the one it has.
    ///
    /// # Errors
    /// The storage's.
    pub fn newer_pass(&self, aid: &ArtifactId, new: &str) -> Result<usize> {
        let sockets = self.sockets_of(aid.as_str());
        let took: Vec<(u64, SocketAttachment, SocketAttachment)> = self.with(aid, |o, now| {
            sockets
                .into_iter()
                .filter(|(_, att)| att.pass.as_deref() != Some(new))
                .filter_map(|(n, att)| {
                    let next = o.socket_newer_pass(&att, new, now)?;
                    Some((n, att, next))
                })
                .collect()
        })?;
        let mut all = self.sockets.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = 0;
        for (n, was, next) in took {
            if let Some(att) = all.get_mut(aid.as_str()).and_then(|of| of.get_mut(&n))
                && *att == was
            {
                *att = next;
                count += 1;
            }
        }
        Ok(count)
    }

    /// When each app object with registered sockets or ended sessions next
    /// wants its alarm, Unix seconds: the soonest, if any.
    fn alarms(&self) -> Vec<(String, i64)> {
        let sockets = self
            .sockets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let now = (self.now)();
        let mut keys: std::collections::BTreeSet<&String> = sockets.keys().collect();
        keys.extend(
            objects
                .iter()
                .filter(|(_, o)| !o.facts().ended.is_empty())
                .map(|(k, _)| k),
        );
        keys.into_iter()
            .filter_map(|aid| {
                let socks: Vec<(u64, SocketAttachment)> = sockets
                    .get(aid)
                    .map(|of| of.iter().map(|(n, a)| (*n, a.clone())).collect())
                    .unwrap_or_default();
                let at = match objects.get(aid) {
                    Some(o) => o.next_alarm(&socks, now)?,
                    // Not woken yet: at once, so it wakes and judges them.
                    None => now,
                };
                Some((aid.clone(), at))
            })
            .collect()
    }

    /// How long until the soonest app object alarm ([`AppSites::ring`]).
    pub fn next_alarm_in(&self) -> Option<std::time::Duration> {
        let now = (self.now)();
        let at = self.alarms().into_iter().map(|(_, at)| at).min()?;
        Some(std::time::Duration::from_secs(
            u64::try_from(at.saturating_sub(now)).unwrap_or(0),
        ))
    }

    /// Runs the alarm of every app object it is due for (see the module
    /// docs' The alarm), asking its shell object through `shell`.
    pub async fn ring(&self, shell: &dyn AccessHost) {
        let now = (self.now)();
        let due: Vec<String> = self
            .alarms()
            .into_iter()
            .filter(|(_, at)| *at <= now)
            .map(|(aid, _)| aid)
            .collect();
        for aid in due {
            let Ok(id) = ArtifactId::parse(&aid) else {
                continue;
            };
            if let Err(e) = self.ring_one(shell, &id).await {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object alarm failed");
            }
        }
    }

    async fn ring_one(&self, shell: &dyn AccessHost, aid: &ArtifactId) -> Result<()> {
        let sockets = self.sockets_of(aid.as_str());
        let step = self.with(aid, |o, now| o.alarm(&sockets, now))?;
        let mut closes = step
            .sockets
            .iter()
            .any(|a| matches!(a, SocketAction::Close { .. }));
        if !step.send.is_empty() {
            match shell
                .call(
                    aid,
                    AccessOp::App {
                        messages: step.send,
                    },
                )
                .await
            {
                Ok(reply) => {
                    let sockets = self.sockets_of(aid.as_str());
                    let step = self.with(aid, |o, now| take_all(o, reply.to_app, &sockets, now))?;
                    for a in &step.sockets {
                        match a {
                            SocketAction::Close { .. } => closes = true,
                            SocketAction::Replace { socket, attachment } => {
                                let mut all =
                                    self.sockets.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(att) =
                                    all.get_mut(aid.as_str()).and_then(|of| of.get_mut(socket))
                                {
                                    *att = attachment.clone();
                                }
                            }
                        }
                    }
                    if !step.send.is_empty() {
                        let _ = shell
                            .call(
                                aid,
                                AccessOp::App {
                                    messages: step.send,
                                },
                            )
                            .await;
                    }
                }
                Err(e) => {
                    tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object alarm did not reach its shell object");
                }
            }
        }
        if closes {
            let open = self.open(aid)?;
            self.tell(aid, open);
        }
        Ok(())
    }

    /// Whether a socket living by `att` that clax `aid`'s app object
    /// refused for `why` may connect again with the pass its browser holds
    /// now: its pass passed the hard limit, or its renewal was refused
    /// while the pass was proved more than [`clax_core::access::REPROOF_S`]
    /// ago, which renews only with a ticket a socket does not carry; the
    /// browser's own cookie is made again meanwhile (the shell's hidden
    /// frame). Any other refusal is final.
    ///
    /// # Errors
    /// The storage's.
    pub fn reproof(&self, aid: &ArtifactId, att: &SocketAttachment, why: &Refusal) -> Result<bool> {
        use clax_core::access::NotServed;
        match why {
            Refusal::NotServed(NotServed::ProvedTooLongAgo) => Ok(true),
            Refusal::RenewalRefused => {
                let Some(pass) = att.pass.as_deref() else {
                    return Ok(false);
                };
                self.with(aid, |o, now| {
                    let Some(current) = &o.facts().current else {
                        return false;
                    };
                    let key = current.shell_key.verifying_key();
                    clax_core::access::verify_pass(pass, &[key], aid.as_str(), now).is_ok_and(|v| {
                        now.saturating_sub(v.claims().proved) > clax_core::access::REPROOF_S
                    })
                })
            }
            _ => Ok(false),
        }
    }

    /// Tells the change hooks that clax `aid`'s site changed (`open`: it is
    /// open to the world), so its sockets are checked again.
    fn tell(&self, aid: &ArtifactId, open: bool) {
        let hooks = self
            .on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for h in hooks {
            h(aid, open);
        }
    }

    /// Forgets what [`AppSites::on_change`] was told: a server built
    /// again over the same app objects tells its own.
    pub fn clear_on_change(&self) {
        self.on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Adds what is told when an app object keeps new facts.
    pub fn on_change(&self, f: OnChange) {
        self.on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(f);
    }

    /// The time, Unix seconds.
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// Runs `f` on clax `aid`'s app object, keeping its facts when `f`
    /// changed them. The object in memory takes `f`'s changes only once
    /// they are kept (rule 3): when keeping fails, it is as it was before
    /// `f`, so what `f` took is taken again, and kept, at its next
    /// delivery, and nothing is acknowledged as kept that storage lacks.
    ///
    /// # Errors
    /// The storage's.
    pub fn with<T>(&self, aid: &ArtifactId, f: impl FnOnce(&mut AppObject, i64) -> T) -> Result<T> {
        // Kept under the lock: two changes of one clax write their facts in
        // the order they made them, so the newer is the one kept.
        let (out, open) = {
            let mut objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
            let obj = objects
                .entry(aid.as_str().to_string())
                .or_insert_with(|| AppObject::wake(aid.as_str(), self.facts.load(aid), nonce()));
            let mut next = obj.clone();
            let out = f(&mut next, (self.now)());
            let open = if next.facts() == obj.facts() {
                None
            } else {
                self.facts.keep(aid, next.facts())?;
                Some(next.facts().current.as_ref().is_some_and(|g| g.open))
            };
            *obj = next;
            (out, open)
        };
        if let Some(open) = open {
            self.tell(aid, open);
        }
        Ok(out)
    }

    /// Whether clax `aid`'s site is open to the world, as its app object
    /// holds it.
    ///
    /// # Errors
    /// The storage's.
    pub fn open(&self, aid: &ArtifactId) -> Result<bool> {
        self.with(aid, |o, _| {
            o.facts().current.as_ref().is_some_and(|g| g.open)
        })
    }

    /// Forgets clax `aid`'s app object and its facts: its storage erased.
    ///
    /// # Errors
    /// The storage's.
    pub fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(aid.as_str());
        self.facts.erase(aid)
    }

    /// Forgets the app objects in memory, as a restart does; their facts
    /// stay in storage.
    pub fn forget_memory(&self) {
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Sends `send` to clax `aid`'s shell object through `shell` and takes
    /// what it answers: the renewal answered, if any. Each renewal it asks
    /// that no other call is asking is in flight until it answers, and the
    /// requests that joined it ([`AppSites::join_or_ask`]) are handed its
    /// answer.
    async fn ask(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        send: Vec<ToShell>,
    ) -> Option<Renewed> {
        if send.is_empty() {
            return None;
        }
        let in_flight = {
            let mut asking = self.asking.lock().unwrap_or_else(|e| e.into_inner());
            let keys = send
                .iter()
                .filter_map(|m| match m {
                    ToShell::Renew { pass, generation } => Some((
                        aid.as_str().to_owned(),
                        clax_core::access::app::RenewalKey {
                            pass: pass.clone(),
                            generation: *generation,
                        },
                    )),
                    _ => None,
                })
                .filter(|k| !asking.contains_key(k))
                .collect::<Vec<_>>();
            for k in &keys {
                asking.insert(k.clone(), Vec::new());
            }
            InFlight { sites: self, keys }
        };
        let (renewed, answers) = self.exchange(shell, aid, send).await;
        in_flight.answer(&answers);
        renewed
    }

    /// Rule 11's one ask at a time: the answer to the renewal `key` of clax
    /// `aid`'s pass, waiting for the call already asking it when there is
    /// one, else asking it now.
    async fn join_or_ask(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        key: &clax_core::access::app::RenewalKey,
    ) -> Option<Renewed> {
        let joined = {
            let mut asking = self.asking.lock().unwrap_or_else(|e| e.into_inner());
            match asking.get_mut(&(aid.as_str().to_owned(), key.clone())) {
                Some(waiting) => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    waiting.push(tx);
                    Some(rx)
                }
                None => None,
            }
        };
        match joined {
            // A call that ends with no answer drops the sender: no answer.
            Some(rx) => rx.await.ok().flatten(),
            None => {
                let again = ToShell::Renew {
                    pass: key.pass.clone(),
                    generation: key.generation,
                };
                self.ask(shell, aid, vec![again]).await
            }
        }
    }

    /// One call of [`AppSites::ask`]'s: `send` to clax `aid`'s shell
    /// object, its answer taken; the renewal answered last, and every
    /// renewal answered.
    async fn exchange(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        send: Vec<ToShell>,
    ) -> (Option<Renewed>, Vec<Renewed>) {
        let reply = match shell.call(aid, AccessOp::App { messages: send }).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object did not reach its shell object");
                return (None, Vec::new());
            }
        };
        let answers: Vec<Renewed> = reply
            .to_app
            .iter()
            .filter_map(|m| match m {
                ToApp::Renewed(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        let step = self.with(aid, |o, now| take_all::<()>(o, reply.to_app, &[], now));
        let step = match step {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object did not keep its facts");
                return (None, Vec::new());
            }
        };
        // Its acknowledgements go back at once; they ask nothing more.
        if !step.send.is_empty() {
            let _ = shell
                .call(
                    aid,
                    AccessOp::App {
                        messages: step.send,
                    },
                )
                .await;
        }
        (step.renewed, answers)
    }

    /// Rules 2, 3 and 11: what clax `aid`'s app object does with `req`,
    /// asking its shell object (`shell`) for the generation it lacks or a
    /// renewal, and waiting for the answer.
    ///
    /// # Errors
    /// The storage's.
    pub async fn decide(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        req: &Request<'_>,
    ) -> Result<Served> {
        let (mut d, send) = self.with(aid, |o, now| o.decide(req, now))?;
        let mut renewed = self.ask(shell, aid, send).await;
        for _ in 0..crate::app_access::ROUNDS {
            match d {
                Decision::Serve(authority) => {
                    return Ok(Served::Serve {
                        authority,
                        pass: None,
                    });
                }
                Decision::ServeRenewed { pass, claims } => {
                    return Ok(Served::Serve {
                        authority: Authority::Pass(claims),
                        pass: Some(pass),
                    });
                }
                Decision::Redirect => return Ok(Served::Redirect),
                Decision::Refuse(Refusal::NoGeneration) if renewed.is_none() => {
                    // Its question was answered (or not): decide once more.
                    let (again, send) = self.with(aid, |o, now| o.decide(req, now))?;
                    if matches!(again, Decision::Refuse(Refusal::NoGeneration)) {
                        return Ok(Served::Refuse(Refusal::NoGeneration));
                    }
                    d = again;
                    renewed = self.ask(shell, aid, send).await;
                }
                Decision::Refuse(r) => return Ok(Served::Refuse(r)),
                Decision::Wait(key) => {
                    if renewed.as_ref().is_none_or(|r| r.key() != key) {
                        // Another request's ask is in flight: this one
                        // waits for its answer (one ask at a time).
                        renewed = self.join_or_ask(shell, aid, &key).await;
                    }
                    let Some(r) = renewed.take().filter(|r| r.key() == key) else {
                        // No answer (the shell object unreachable): on an
                        // open site the request is a visitor's (rule 2).
                        return self.or_visitor(aid, req, Refusal::RenewalRefused);
                    };
                    let (next, send) = self.with(aid, |o, now| o.decide_renewed(&r, req, now))?;
                    d = next;
                    renewed = self.ask(shell, aid, send).await;
                }
            }
        }
        self.or_visitor(aid, req, Refusal::RenewalRefused)
    }

    /// `req` served as an anonymous visitor's when its site is open to the
    /// world and that is enough for it (rule 2); else refused for `why`.
    fn or_visitor(&self, aid: &ArtifactId, req: &Request<'_>, why: Refusal) -> Result<Served> {
        let anon = Request {
            pass: None,
            page_load: false,
            ..*req
        };
        let (d, _) = self.with(aid, |o, now| o.decide(&anon, now))?;
        Ok(match d {
            Decision::Serve(Authority::Visitor) => Served::Serve {
                authority: Authority::Visitor,
                pass: None,
            },
            _ => Served::Refuse(why),
        })
    }

    /// Rule 10: why a socket living by `att` on clax `aid`'s site may carry
    /// no message now by the time alone (its pass's session expired, or
    /// the pass passed the hard limit), whatever its alarm has done yet
    /// ([`AppObject::socket_lapsed`]).
    ///
    /// # Errors
    /// The storage's.
    pub fn socket_lapsed(
        &self,
        aid: &ArtifactId,
        att: &SocketAttachment,
    ) -> Result<Option<Refusal>> {
        self.with(aid, |o, now| o.socket_lapsed(att, now))
    }

    /// Rule 10: whether a socket living by `att` goes on, renewing its pass
    /// in place when it is held (the socket waits meanwhile): its state, and
    /// the attachment it lives by from now on.
    ///
    /// # Errors
    /// The storage's.
    pub async fn socket(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        att: &SocketAttachment,
    ) -> Result<(SocketState, SocketAttachment)> {
        let mut att = att.clone();
        for _ in 0..ROUNDS {
            let (state, send) = self.with(aid, |o, now| o.socket(&att, now))?;
            if state != SocketState::Held {
                return Ok((state, att));
            }
            let r = match self.ask(shell, aid, send).await {
                Some(r) => r,
                // A renewal of this pass already in flight (another socket
                // or request on it): this socket waits for that ask's
                // answer, as a request does, and asks only when none is in
                // flight (rule 11: one ask at a time).
                None => {
                    let generation =
                        self.with(aid, |o, _| o.facts().current.as_ref().map(|g| g.generation))?;
                    let (Some(generation), Some(pass)) = (generation, att.pass.clone()) else {
                        continue;
                    };
                    let key = clax_core::access::app::RenewalKey { pass, generation };
                    match self.join_or_ask(shell, aid, &key).await {
                        Some(r) => r,
                        None => continue,
                    }
                }
            };
            if att.pass.as_deref() != Some(r.pass.as_str()) {
                continue;
            }
            match r.renewed {
                Some(p) => {
                    self.renewed_sockets(aid.as_str(), &r.pass, &p);
                    att.pass = Some(p);
                }
                // A refusal asked at an older generation than the one held
                // now closes nothing: the socket asks again at that one
                // (rule 10).
                None => {
                    let held =
                        self.with(aid, |o, _| o.facts().current.as_ref().map(|g| g.generation))?;
                    if held.is_some_and(|g| r.generation < g) {
                        continue;
                    }
                    return Ok((SocketState::Close(Refusal::RenewalRefused), att));
                }
            }
        }
        Ok((SocketState::Held, att))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AppLink for AppSites {
    async fn deliver(&self, aid: &ArtifactId, msgs: Vec<ToApp>) -> Result<Vec<ToShell>> {
        self.with(aid, |obj, now| take_all::<()>(obj, msgs, &[], now).send)
    }

    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        AppSites::erase(self, aid)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::access::messages::EndedSession;
    use clax_core::db::Level;
    use std::sync::{Arc, OnceLock, Weak};

    /// Facts kept in memory, each write checking that the app objects'
    /// lock is held while it is made.
    #[derive(Default)]
    struct UnderLock {
        sites: OnceLock<Weak<AppSites>>,
        kept: std::sync::Mutex<Vec<StoredFacts>>,
    }

    impl FactsStore for UnderLock {
        fn load(&self, _: &ArtifactId) -> StoredFacts {
            StoredFacts::default()
        }

        fn keep(&self, _: &ArtifactId, facts: &StoredFacts) -> Result<()> {
            let sites = self.sites.get().and_then(Weak::upgrade).expect("the sites");
            assert!(
                sites.objects.try_lock().is_err(),
                "facts are written while the lock that ordered them is held"
            );
            self.kept.lock().unwrap().push(facts.clone());
            Ok(())
        }

        fn erase(&self, _: &ArtifactId) -> Result<()> {
            Ok(())
        }
    }

    /// A shell object never reached.
    struct Away;

    #[async_trait::async_trait]
    impl AccessHost for Away {
        async fn call(
            &self,
            _: &ArtifactId,
            _: AccessOp,
        ) -> Result<crate::access_host::AccessReply> {
            Err(clax_core::CoreError::TaskFailed)
        }

        async fn erase(&self, _: &ArtifactId) -> Result<()> {
            Ok(())
        }
    }

    /// A shell object that renews every pass it is asked to, its first
    /// call held until the test releases it.
    struct Gate {
        key: clax_core::access::SigningKey,
        calls: std::sync::atomic::AtomicUsize,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl AccessHost for Gate {
        async fn call(
            &self,
            _: &ArtifactId,
            op: AccessOp,
        ) -> Result<crate::access_host::AccessReply> {
            let AccessOp::App { messages } = op else {
                return Ok(Default::default());
            };
            if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                self.entered.notify_one();
                self.release.notified().await;
            }
            let to_app = messages
                .into_iter()
                .filter_map(|m| match m {
                    ToShell::Renew { pass, generation } => {
                        let mut claims = clax_core::access::verify_pass(
                            &pass,
                            &[self.key.verifying_key()],
                            "7q3k9mzx2b4t",
                            1_800_000_000,
                        )
                        .ok()?
                        .claims()
                        .clone();
                        claims.generation = generation;
                        let renewed = self.key.sign_pass(&claims).ok()?.expose().to_owned();
                        Some(ToApp::Renewed(Renewed {
                            pass,
                            generation,
                            renewed: Some(renewed),
                        }))
                    }
                    _ => None,
                })
                .collect();
            Ok(crate::access_host::AccessReply {
                to_app,
                ..Default::default()
            })
        }

        async fn erase(&self, _: &ArtifactId) -> Result<()> {
            Ok(())
        }
    }

    /// Rules 10 and 11: a socket whose pass another socket is renewing
    /// waits for that ask's answer rather than asking again, and both live
    /// by the renewed pass rather than being held past their rounds.
    #[tokio::test]
    async fn sockets_on_one_pass_share_one_ask() {
        use clax_core::access::app::{SocketAttachment, SocketState};
        let (sites, aid, key, stale) = stale_pass(false);
        let gate = Arc::new(Gate {
            key,
            calls: 0.into(),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let att = SocketAttachment {
            pass: Some(stale),
            needs: Level::View,
        };
        let socket = |sites: Arc<AppSites>, gate: Arc<Gate>| {
            let (aid, att) = (aid.clone(), att.clone());
            tokio::spawn(async move { sites.socket(&*gate, &aid, &att).await })
        };
        let first = socket(sites.clone(), gate.clone());
        gate.entered.notified().await;
        let second = socket(sites.clone(), gate.clone());
        let waiting = || {
            sites
                .asking
                .lock()
                .unwrap()
                .values()
                .map(Vec::len)
                .sum::<usize>()
        };
        // Until the second socket has joined the first's ask, or ended.
        while waiting() == 0 && !second.is_finished() {
            tokio::task::yield_now().await;
        }
        gate.release.notify_one();
        for socket in [first, second] {
            let (state, renewed) = socket.await.unwrap().unwrap();
            assert!(matches!(state, SocketState::Live(_)), "{state:?}");
            assert_ne!(renewed.pass, att.pass, "it lives by the renewed pass");
        }
        assert_eq!(
            gate.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one ask for the two sockets"
        );
    }

    /// A shell object that refuses the renewal asked at generation 2, after
    /// its app object took generation 3 (a change came in meanwhile), and
    /// renews the one asked at 3.
    struct LateRefusal {
        key: clax_core::access::SigningKey,
        sites: OnceLock<Weak<AppSites>>,
    }

    #[async_trait::async_trait]
    impl AccessHost for LateRefusal {
        async fn call(
            &self,
            aid: &ArtifactId,
            op: AccessOp,
        ) -> Result<crate::access_host::AccessReply> {
            use clax_core::access::messages::Generation;
            let AccessOp::App { messages } = op else {
                return Ok(Default::default());
            };
            let mut to_app = Vec::new();
            for m in messages {
                let ToShell::Renew { pass, generation } = m else {
                    continue;
                };
                let renewed = if generation == 2 {
                    let sites = self.sites.get().and_then(Weak::upgrade).expect("the sites");
                    let raise = ToApp::Generation(Generation {
                        generation: 3,
                        open: false,
                        shell_key: self.key.verifying_key().into(),
                    });
                    let _raised =
                        sites.with(aid, |o, now| take_all::<()>(o, vec![raise], &[], now))?;
                    None
                } else {
                    let mut claims = clax_core::access::verify_pass(
                        &pass,
                        &[self.key.verifying_key()],
                        aid.as_str(),
                        1_800_000_000,
                    )
                    .expect("its own pass")
                    .claims()
                    .clone();
                    claims.generation = generation;
                    Some(
                        self.key
                            .sign_pass(&claims)
                            .expect("signed")
                            .expose()
                            .to_owned(),
                    )
                };
                to_app.push(ToApp::Renewed(Renewed {
                    pass,
                    generation,
                    renewed,
                }));
            }
            Ok(crate::access_host::AccessReply {
                to_app,
                ..Default::default()
            })
        }

        async fn erase(&self, _: &ArtifactId) -> Result<()> {
            Ok(())
        }
    }

    /// Rule 10: a socket whose renewal asked at generation 2 is refused
    /// after its app object took generation 3 is not closed by that late
    /// refusal: it asks again at 3, and lives by the answer.
    #[tokio::test]
    async fn a_refusal_asked_at_an_older_generation_closes_no_socket() {
        use clax_core::access::app::{SocketAttachment, SocketState};
        let (sites, aid, key, stale) = stale_pass(false);
        let shell = LateRefusal {
            key,
            sites: OnceLock::new(),
        };
        assert!(shell.sites.set(Arc::downgrade(&sites)).is_ok());
        let att = SocketAttachment {
            pass: Some(stale),
            needs: Level::View,
        };
        let (state, now) = sites.socket(&shell, &aid, &att).await.unwrap();
        assert!(matches!(state, SocketState::Live(_)), "{state:?}");
        assert_ne!(now.pass, att.pass, "it lives by the pass renewed at 3");
    }

    /// Rule 11: one ask at a time for a pass and generation. A request
    /// whose pass another request is renewing waits for that ask's answer
    /// rather than asking again, and both are served on the renewed pass.
    #[tokio::test]
    async fn requests_waiting_on_one_pass_share_one_ask() {
        let (sites, aid, key, stale) = stale_pass(false);
        let gate = Arc::new(Gate {
            key,
            calls: 0.into(),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let request = |sites: Arc<AppSites>, gate: Arc<Gate>| {
            let (aid, pass) = (aid.clone(), stale.clone());
            tokio::spawn(async move {
                let req = Request {
                    pass: Some(&pass),
                    needs: Level::Public,
                    page_load: false,
                };
                sites.decide(&*gate, &aid, &req).await
            })
        };
        let first = request(sites.clone(), gate.clone());
        gate.entered.notified().await;
        let second = request(sites.clone(), gate.clone());
        let waiting = || {
            sites
                .asking
                .lock()
                .unwrap()
                .values()
                .map(Vec::len)
                .sum::<usize>()
        };
        // Until the second request has joined the first's ask, or ended.
        while waiting() == 0 && !second.is_finished() {
            tokio::task::yield_now().await;
        }
        gate.release.notify_one();
        let (first, second) = (first.await.unwrap(), second.await.unwrap());
        assert_eq!(
            gate.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one ask for the two requests"
        );
        for served in [first, second] {
            let served = served.unwrap();
            assert!(
                matches!(&served, Served::Serve { pass: Some(p), .. } if *p != stale),
                "{served:?}"
            );
        }
        assert!(
            sites.asking.lock().unwrap().is_empty(),
            "nothing left in flight"
        );
    }

    /// Rules 10 and 11: a held socket whose pass a request is renewing
    /// waits for that ask's answer rather than asking again, and lives by
    /// the pass it renews.
    #[tokio::test]
    async fn a_socket_and_a_request_on_one_pass_share_one_ask() {
        use clax_core::access::app::{SocketAttachment, SocketState};
        let (sites, aid, key, stale) = stale_pass(false);
        let gate = Arc::new(Gate {
            key,
            calls: 0.into(),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let request = {
            let (sites, gate, aid, pass) =
                (sites.clone(), gate.clone(), aid.clone(), stale.clone());
            tokio::spawn(async move {
                let req = Request {
                    pass: Some(&pass),
                    needs: Level::Public,
                    page_load: false,
                };
                sites.decide(&*gate, &aid, &req).await
            })
        };
        gate.entered.notified().await;
        let socket = {
            let (sites, gate, aid) = (sites.clone(), gate.clone(), aid.clone());
            let att = SocketAttachment {
                pass: Some(stale.clone()),
                needs: Level::View,
            };
            tokio::spawn(async move { sites.socket(&*gate, &aid, &att).await })
        };
        let waiting = || {
            sites
                .asking
                .lock()
                .unwrap()
                .values()
                .map(Vec::len)
                .sum::<usize>()
        };
        // Until the socket has joined the request's ask, or ended.
        while waiting() == 0 && !socket.is_finished() {
            tokio::task::yield_now().await;
        }
        gate.release.notify_one();
        let served = request.await.unwrap().unwrap();
        let (state, now) = socket.await.unwrap().unwrap();
        assert_eq!(
            gate.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one ask for the request and the socket"
        );
        assert!(
            matches!(&served, Served::Serve { pass: Some(p), .. } if *p != stale),
            "{served:?}"
        );
        assert!(matches!(state, SocketState::Live(_)), "{state:?}");
        assert!(
            now.pass.is_some_and(|p| p != stale),
            "it lives by the renewed pass"
        );
        assert!(
            sites.asking.lock().unwrap().is_empty(),
            "nothing left in flight"
        );
    }

    /// Sites whose clax `aid` holds generation 2 (open to the world when
    /// `open`), and a view pass of the generation before, signed by the
    /// shell object's key.
    fn stale_pass(
        open: bool,
    ) -> (
        Arc<AppSites>,
        ArtifactId,
        clax_core::access::SigningKey,
        String,
    ) {
        use clax_core::access::messages::Generation;
        use clax_core::access::{Holder, PassClaims, SessionHolder, SigningKey};
        let key = SigningKey::from_seed(&[2; 32]);
        let aid = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let now = 1_800_000_000;
        let store = Arc::new(MemoryFacts::default());
        let facts = StoredFacts {
            current: Some(Generation {
                generation: 2,
                open,
                shell_key: key.verifying_key().into(),
            }),
            ended: Default::default(),
        };
        store.keep(&aid, &facts).unwrap();
        let stale = key
            .sign_pass(&PassClaims {
                clax: aid.as_str().into(),
                level: Level::View,
                generation: 1,
                proved: now,
                holder: Holder::Session(SessionHolder {
                    person: "per_sam".into(),
                    session: "sam".into(),
                    session_expires: now + 86_400,
                }),
            })
            .unwrap()
            .expose()
            .to_owned();
        let sites = Arc::new(AppSites::new(store, Arc::new(move || now)));
        (sites, aid, key, stale)
    }

    /// Sites on `clock` whose clax holds generation 2, closed to the
    /// world, and a view pass of that generation proved at `t0` for a
    /// session expiring at `expires`.
    fn fresh_pass(
        clock: Arc<std::sync::atomic::AtomicI64>,
        expires: i64,
    ) -> (Arc<AppSites>, ArtifactId, String) {
        use clax_core::access::messages::Generation;
        use clax_core::access::{Holder, PassClaims, SessionHolder, SigningKey};
        let key = SigningKey::from_seed(&[2; 32]);
        let aid = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let t0 = clock.load(std::sync::atomic::Ordering::SeqCst);
        let store = Arc::new(MemoryFacts::default());
        let facts = StoredFacts {
            current: Some(Generation {
                generation: 2,
                open: false,
                shell_key: key.verifying_key().into(),
            }),
            ended: Default::default(),
        };
        store.keep(&aid, &facts).unwrap();
        let pass = key
            .sign_pass(&PassClaims {
                clax: aid.as_str().into(),
                level: Level::View,
                generation: 2,
                proved: t0,
                holder: Holder::Session(SessionHolder {
                    person: "per_sam".into(),
                    session: "sam".into(),
                    session_expires: expires,
                }),
            })
            .unwrap()
            .expose()
            .to_owned();
        let now: Now = Arc::new(move || clock.load(std::sync::atomic::Ordering::SeqCst));
        (Arc::new(AppSites::new(store, now)), aid, pass)
    }

    /// A view pass for session `session` of clax `aid` at generation 2,
    /// proved at `proved`, signed by the key [`fresh_pass`] signs with.
    fn pass_for(aid: &ArtifactId, session: &str, proved: i64, expires: i64) -> String {
        use clax_core::access::{Holder, PassClaims, SessionHolder, SigningKey};
        SigningKey::from_seed(&[2; 32])
            .sign_pass(&PassClaims {
                clax: aid.as_str().into(),
                level: Level::View,
                generation: 2,
                proved,
                holder: Holder::Session(SessionHolder {
                    person: format!("per_{session}"),
                    session: session.into(),
                    session_expires: expires,
                }),
            })
            .unwrap()
            .expose()
            .to_owned()
    }

    /// Rule 12: a newer pass a browser presents is taken by the registered
    /// sockets of its own session alone, which live by it from then on (the
    /// alarm reckons their hard limit from it); an older pass, or the same
    /// one again, is taken by none.
    #[tokio::test]
    async fn a_socket_takes_a_newer_pass_of_its_own_session_and_lives_by_it() {
        use clax_core::access::HARD_LIMIT_S;
        use clax_core::access::app::SocketAttachment;
        use std::sync::atomic::{AtomicI64, Ordering};
        let t0 = 1_800_000_000;
        let expires = t0 + 3 * 86_400;
        let clock = Arc::new(AtomicI64::new(t0));
        let (sites, aid, first) = fresh_pass(clock.clone(), expires);
        let att = |pass: &str| SocketAttachment {
            pass: Some(pass.to_owned()),
            needs: Level::Public,
        };
        let sams = sites.hold_socket(&aid, att(&first));
        let mias_pass = pass_for(&aid, "mia", t0, expires);
        let mias = sites.hold_socket(&aid, att(&mias_pass));
        clock.store(t0 + 3_000, Ordering::SeqCst);
        let newer = pass_for(&aid, "sam", t0 + 3_000, expires);
        assert_eq!(sites.newer_pass(&aid, &newer).unwrap(), 1, "Sam's alone");
        assert_eq!(sams.pass().as_deref(), Some(newer.as_str()));
        assert_eq!(mias.pass().as_deref(), Some(mias_pass.as_str()));
        assert_eq!(sites.newer_pass(&aid, &newer).unwrap(), 0, "taken already");
        assert_eq!(sites.newer_pass(&aid, &first).unwrap(), 0, "older");
        assert_eq!(sams.pass().as_deref(), Some(newer.as_str()));
        drop(mias);
        assert_eq!(
            sites.next_alarm_in(),
            Some(std::time::Duration::from_secs((HARD_LIMIT_S + 1) as u64)),
            "the hard limit of the newer pass"
        );
    }

    /// The alarm tells a site its registered socket is refused when the
    /// socket's session expires, and when its pass passes the hard limit,
    /// with no other event; not a second before; and not once the socket
    /// is gone.
    #[tokio::test]
    async fn the_alarm_closes_a_socket_at_its_sessions_expiry_and_at_the_hard_limit() {
        use clax_core::access::HARD_LIMIT_S;
        use clax_core::access::app::{SocketAttachment, SocketState};
        use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
        let t0 = 1_800_000_000;
        for (expires, at) in [
            (t0 + 1_000, t0 + 1_000),
            (t0 + 3 * 86_400, t0 + HARD_LIMIT_S + 1),
        ] {
            let clock = Arc::new(AtomicI64::new(t0));
            let (sites, aid, pass) = fresh_pass(clock.clone(), expires);
            let told = Arc::new(AtomicUsize::new(0));
            let t = told.clone();
            sites.on_change(Arc::new(move |_, _| {
                t.fetch_add(1, Ordering::SeqCst);
            }));
            let att = SocketAttachment {
                pass: Some(pass),
                needs: Level::Public,
            };
            let held = sites.hold_socket(&aid, att.clone());
            let (state, _) = sites.socket(&Away, &aid, &att).await.unwrap();
            assert!(matches!(state, SocketState::Live(_)), "{state:?}");
            assert_eq!(
                sites.next_alarm_in(),
                Some(std::time::Duration::from_secs((at - t0) as u64))
            );
            clock.store(at - 1, Ordering::SeqCst);
            sites.ring(&Away).await;
            assert_eq!(told.load(Ordering::SeqCst), 0, "not due yet");
            clock.store(at, Ordering::SeqCst);
            sites.ring(&Away).await;
            assert_eq!(told.load(Ordering::SeqCst), 1, "its site told at {at}");
            let (state, _) = sites.socket(&Away, &aid, &att).await.unwrap();
            assert!(matches!(state, SocketState::Close(_)), "{state:?}");
            drop(held);
            assert_eq!(sites.next_alarm_in(), None, "no socket, nothing ended");
        }
    }

    /// An ended session is kept until the hard limit passes, then the
    /// alarm forgets it, with no other event.
    #[tokio::test]
    async fn the_alarm_forgets_an_ended_session_past_the_hard_limit() {
        use clax_core::access::HARD_LIMIT_S;
        use std::sync::atomic::{AtomicI64, Ordering};
        let t0 = 1_800_000_000;
        let clock = Arc::new(AtomicI64::new(t0));
        let (sites, aid, _) = fresh_pass(clock.clone(), t0 + 86_400);
        let ended = ToApp::SessionEnded(EndedSession {
            session: "sam".into(),
            learned_at: t0,
        });
        let step = sites
            .with(&aid, |o, now| take_all::<()>(o, vec![ended], &[], now))
            .unwrap();
        assert_eq!(step.writes.len(), 1, "the ended session kept");
        let kept = |sites: &AppSites| sites.with(&aid, |o, _| o.facts().ended.len()).unwrap();
        assert_eq!(kept(&sites), 1);
        assert_eq!(
            sites.next_alarm_in(),
            Some(std::time::Duration::from_secs((HARD_LIMIT_S + 1) as u64))
        );
        clock.store(t0 + HARD_LIMIT_S, Ordering::SeqCst);
        sites.ring(&Away).await;
        assert_eq!(kept(&sites), 1, "kept within the hard limit");
        clock.store(t0 + HARD_LIMIT_S + 1, Ordering::SeqCst);
        sites.ring(&Away).await;
        assert_eq!(kept(&sites), 0, "forgotten past it");
        assert_eq!(sites.next_alarm_in(), None);
        // Its storage holds none either: a wake from it keeps none.
        sites.forget_memory();
        assert_eq!(kept(&sites), 0);
    }

    #[tokio::test]
    async fn an_open_site_serves_a_visitor_when_a_renewal_finds_no_shell() {
        for (open, want) in [
            (
                true,
                Served::Serve {
                    authority: Authority::Visitor,
                    pass: None,
                },
            ),
            (false, Served::Refuse(Refusal::RenewalRefused)),
        ] {
            // A pass of the generation before: its request waits on a
            // renewal no shell object answers.
            let (sites, aid, _, stale) = stale_pass(open);
            let req = Request {
                pass: Some(&stale),
                needs: Level::Public,
                page_load: false,
            };
            assert_eq!(
                sites.decide(&Away, &aid, &req).await.unwrap(),
                want,
                "open: {open}"
            );
        }
    }

    /// Facts in memory whose writes fail while `failing` is set.
    #[derive(Default)]
    struct Flaky {
        facts: MemoryFacts,
        failing: std::sync::atomic::AtomicBool,
    }

    impl FactsStore for Flaky {
        fn load(&self, aid: &ArtifactId) -> StoredFacts {
            self.facts.load(aid)
        }

        fn keep(&self, aid: &ArtifactId, facts: &StoredFacts) -> Result<()> {
            if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(clax_core::CoreError::TaskFailed);
            }
            self.facts.keep(aid, facts)
        }

        fn erase(&self, aid: &ArtifactId) -> Result<()> {
            self.facts.erase(aid)
        }
    }

    /// Rule 3: a generation whose write failed is not held in memory
    /// either, so nothing answers it as kept, and its next delivery takes
    /// it and keeps it.
    #[tokio::test]
    async fn a_generation_whose_write_failed_is_taken_again_at_its_next_delivery() {
        use clax_core::access::SigningKey;
        use clax_core::access::messages::Generation;
        use std::sync::atomic::Ordering;
        let key = SigningKey::from_seed(&[2; 32]);
        let aid = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        let generation = |n| Generation {
            generation: n,
            open: false,
            shell_key: key.verifying_key().into(),
        };
        let store = Arc::new(Flaky::default());
        let held = StoredFacts {
            current: Some(generation(4)),
            ended: Default::default(),
        };
        store.keep(&aid, &held).unwrap();
        let sites = AppSites::new(store.clone(), Arc::new(|| 1_800_000_000));
        let stored = || store.load(&aid).current.map(|g| g.generation);
        store.failing.store(true, Ordering::SeqCst);
        let out = sites
            .deliver(&aid, vec![ToApp::Generation(generation(5))])
            .await;
        assert!(out.is_err(), "a failed write answers nothing: {out:?}");
        assert_eq!(stored(), Some(4));
        let in_memory = sites
            .with(&aid, |o, _| {
                o.facts().current.as_ref().map(|g| g.generation)
            })
            .unwrap();
        assert_eq!(in_memory, Some(4), "memory holds only what was kept");
        store.failing.store(false, Ordering::SeqCst);
        let back = sites
            .deliver(&aid, vec![ToApp::Generation(generation(5))])
            .await
            .unwrap();
        assert_eq!(back, [ToShell::GenerationKept { generation: 5 }]);
        assert_eq!(stored(), Some(5), "acknowledged only once kept");
    }

    #[test]
    fn an_app_objects_facts_are_written_in_the_order_they_changed() {
        let store = Arc::new(UnderLock::default());
        let sites = Arc::new(AppSites::new(store.clone(), Arc::new(|| 1_000)));
        assert!(store.sites.set(Arc::downgrade(&sites)).is_ok());
        let aid = ArtifactId::parse("7q3k9mzx2b4t").unwrap();
        for s in ["s1", "s2"] {
            let ended = ToApp::SessionEnded(EndedSession {
                session: s.into(),
                learned_at: 1_000,
            });
            let step = sites
                .with(&aid, |o, now| take_all::<()>(o, vec![ended], &[], now))
                .unwrap();
            assert_eq!(step.writes.len(), 1, "one session ended, kept");
        }
        let kept = store.kept.lock().unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[1].ended.len(), 2, "the newer facts are the last kept");
    }
}
