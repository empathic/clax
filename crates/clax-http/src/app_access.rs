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

use crate::access_host::{AccessHost, AccessOp};
use clax_core::access::app::{
    AppObject, Authority, Decision, Refusal, Request, SocketAttachment, SocketState, Step,
    StoredFacts,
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
    /// changed them.
    ///
    /// # Errors
    /// The storage's.
    pub fn with<T>(&self, aid: &ArtifactId, f: impl FnOnce(&mut AppObject, i64) -> T) -> Result<T> {
        let (out, changed) = {
            let mut objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
            let obj = objects
                .entry(aid.as_str().to_string())
                .or_insert_with(|| AppObject::wake(aid.as_str(), self.facts.load(aid), nonce()));
            let before = obj.facts().clone();
            let out = f(obj, (self.now)());
            let changed = (*obj.facts() != before).then(|| obj.facts().clone());
            (out, changed)
        };
        if let Some(facts) = changed {
            self.facts.keep(aid, &facts)?;
            let open = facts.current.as_ref().is_some_and(|g| g.open);
            let hooks = self
                .on_change
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for h in hooks {
                h(aid, open);
            }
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
    /// what it answers: the renewal answered, if any.
    async fn ask(
        &self,
        shell: &dyn AccessHost,
        aid: &ArtifactId,
        send: Vec<ToShell>,
    ) -> Option<Renewed> {
        if send.is_empty() {
            return None;
        }
        let reply = match shell.call(aid, AccessOp::App { messages: send }).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object did not reach its shell object");
                return None;
            }
        };
        let step = self.with(aid, |o, now| take_all::<()>(o, reply.to_app, &[], now));
        let step = match step {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's app object did not keep its facts");
                return None;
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
        step.renewed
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
                        // Another request's ask is in flight: this one asks
                        // too, and the shell object answers each.
                        let again = ToShell::Renew {
                            pass: key.pass.clone(),
                            generation: key.generation,
                        };
                        renewed = self.ask(shell, aid, vec![again]).await;
                    }
                    let Some(r) = renewed.take().filter(|r| r.key() == key) else {
                        return Ok(Served::Refuse(Refusal::RenewalRefused));
                    };
                    let (next, send) = self.with(aid, |o, now| o.decide_renewed(&r, req, now))?;
                    d = next;
                    renewed = self.ask(shell, aid, send).await;
                }
            }
        }
        Ok(Served::Refuse(Refusal::RenewalRefused))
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
                // or request on it): this socket asks too, as a request
                // does, and the shell object answers each.
                None => {
                    let generation =
                        self.with(aid, |o, _| o.facts().current.as_ref().map(|g| g.generation))?;
                    let (Some(generation), Some(pass)) = (generation, att.pass.clone()) else {
                        continue;
                    };
                    let again = vec![ToShell::Renew { pass, generation }];
                    match self.ask(shell, aid, again).await {
                        Some(r) => r,
                        None => continue,
                    }
                }
            };
            if att.pass.as_deref() != Some(r.pass.as_str()) {
                continue;
            }
            match r.renewed {
                Some(p) => att.pass = Some(p),
                None => return Ok((SocketState::Close(Refusal::RenewalRefused), att)),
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
