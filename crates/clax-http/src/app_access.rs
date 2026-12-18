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
//! answers: on the Worker in the clax's artifact object, on a local daemon
//! in [`LocalApps`] (a file per clax in the home).

#[cfg(not(target_arch = "wasm32"))]
use clax_core::access::app::StoredFacts;
use clax_core::access::app::{AppObject, SocketAttachment, Step};
use clax_core::access::messages::{ToApp, ToShell};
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

/// Each clax's app object on a local daemon: in memory, its facts in
/// `artifacts/<ID>/app-access.json` in the home, written before an answer
/// leaves. A file that is missing or does not parse is storage erased: the
/// app object asks for the generation again (rule 3).
#[cfg(not(target_arch = "wasm32"))]
pub struct LocalApps {
    home: clax_core::Home,
    now: Now,
    objects: std::sync::Mutex<std::collections::HashMap<String, AppObject>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalApps {
    pub fn new(home: clax_core::Home, now: Now) -> LocalApps {
        LocalApps {
            home,
            now,
            objects: std::sync::Mutex::default(),
        }
    }

    /// Where clax `aid`'s app object keeps its facts.
    pub fn facts_path(&self, aid: &ArtifactId) -> std::path::PathBuf {
        self.home.artifact_dir(aid).join("app-access.json")
    }

    fn load(path: &std::path::Path) -> StoredFacts {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn keep(path: &std::path::Path, facts: &StoredFacts) -> Result<()> {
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

    /// Runs `f` on clax `aid`'s app object (woken from its file at its first
    /// use), keeping its facts when `f` changed them.
    ///
    /// # Errors
    /// The file system's.
    pub fn with<T>(&self, aid: &ArtifactId, f: impl FnOnce(&mut AppObject, i64) -> T) -> Result<T> {
        let path = self.facts_path(aid);
        let mut objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        let obj = objects
            .entry(aid.as_str().to_string())
            .or_insert_with(|| AppObject::wake(aid.as_str(), Self::load(&path), nonce()));
        let before = obj.facts().clone();
        let out = f(obj, (self.now)());
        if *obj.facts() != before {
            Self::keep(&path, obj.facts())?;
        }
        Ok(out)
    }

    /// Forgets clax `aid`'s app object and its facts: its storage erased.
    ///
    /// # Errors
    /// The file system's.
    pub fn erase(&self, aid: &ArtifactId) -> Result<()> {
        let mut objects = self.objects.lock().unwrap_or_else(|e| e.into_inner());
        objects.remove(aid.as_str());
        match std::fs::remove_file(self.facts_path(aid)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Forgets the app objects in memory, as a restart does; their facts
    /// stay in their files.
    pub fn forget_memory(&self) {
        self.objects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl AppLink for std::sync::Arc<LocalApps> {
    async fn deliver(&self, aid: &ArtifactId, msgs: Vec<ToApp>) -> Result<Vec<ToShell>> {
        let (apps, aid) = (self.clone(), aid.clone());
        clax_rt::spawn_blocking(move || {
            apps.with(&aid, |obj, now| take_all::<()>(obj, msgs, &[], now).send)
        })
        .await
        .map_err(|_| clax_core::CoreError::TaskFailed)?
    }

    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        LocalApps::erase(self, aid)
    }
}
