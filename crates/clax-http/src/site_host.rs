//! Where each artifact's site is served: by this server's own store (the
//! daemon), or by a server of the artifact's own over a store of its own
//! (each clax's Durable Object on the Worker), which the instance's store
//! hands a copy of the rows its site reads ([`clax_store::clax_rows`]) while it stays the system of
//! record. A [`SiteHost`] is that hand-off: [`LocalSites`] does nothing.
//!
//! The instance's half:
//!
//! - [`SiteSync`] sends every artifact's rows, with its admitted holders',
//!   to its own server at its creation and whenever what its site reads
//!   changes: on the events of [`SiteSync::hear`], which every write of
//!   those rows publishes, however it arrived; a request refused before it
//!   wrote publishes none, and so sends nothing. A change of whose reading
//!   (a person's, or a browser session's end,
//!   `clax_core::events::AccessOf`) sends that holder's rows alone, to the
//!   artifacts it was admitted to (`clax_admissions_by_holder`,
//!   `clax_admissions_by_browser`), and a person's own admitted artifacts
//!   whole. The host calls [`SiteSync::flush`] after each request and before its
//!   answer leaves, so the next site request after a revocation's answer
//!   is refused. The artifacts made before the sync ran are sent by
//!   [`SiteSync::pass`], a bounded batch at a time from the host's alarm,
//!   resumed after the last artifact sent ([`clax_store::Store::clax_sync_state`]);
//!   the store records when a pass first sent every artifact.
//! - [`pull`], when an artifact's own server that holds no copy asks for
//!   one: its copy is sent as [`SiteSync`] sends any, and the answer
//!   ([`Pulled`]) says whether the instance holds the artifact and whether
//!   a pass has sent every artifact its copy.
//! - [`hand_off`], at each site code minted
//!   (`clax_server::routes::site_signin`): the artifact's app data is
//!   moved to its own store first (`AppDataHost`), the admission is
//!   recorded ([`clax_store::Store::clax_admit`]), and one call hands the
//!   artifact's rows, the holder's rows and the code's row to its server:
//!   the code redeems there, and the instance keeps no copy of it.
//! - [`admit_room`], as the instance decides an app host room socket of a
//!   hosted browser session that an artifact's own server holds: the
//!   session's holder is admitted, as for a code, and its rows sent.
//!
//! Copies of one artifact are read and sent one at a time ([`Sends`]), so
//! a copy read later never arrives before one read earlier.
//!
//! The first copy the instance sends an artifact's own server (by
//! [`SiteSync`], [`pull`] or [`hand_off`]) carries the site sessions the
//! instance's own store made for it before ([`first_sessions`]: each by
//! the SHA-256 of its ID alone), with an admission recorded for each
//! one's holder, so its visitors stay signed in and a later change to
//! whose reading reaches them there; no later copy carries them, and the
//! server takes them in only while it holds no copy, so neither can bring
//! back a session that ended. The first whole copy also moves a live
//! artifact's app data to its own store first, as a code handed off does,
//! since its server never moves it.
//!
//! The clax's half is [`take_in`]: it imports a [`SiteCopy`], keeps its
//! code, and brings what its server holds in memory in step (the live
//! page set, a page a join merged away included,
//! `clax_store::Store::live_origin`; the hidden set and the visibility
//! generation move with the import itself), then tells its own room
//! sockets to check again.

use clax_core::events::AccessOf;
use clax_core::{ArtifactId, CoreError, Event, Result};
use clax_store::clax_admissions::Admission;
use clax_store::clax_rows::ClaxRows;
use clax_store::site_sessions::{Holder, SiteCode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

/// One call to an artifact's own server: the rows it takes in, in order
/// ([`clax_store::Store::import_clax`]), the code it is to redeem, if any,
/// and the keys the instance's site visitors are known by
/// ([`crate::site_access::VisitorKeys`]), so its visitor secrets and IDs
/// are the instance's. It never carries the owner's token: the server
/// acts as the owner, for an owner's site session, with a secret of its
/// own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteCopy {
    pub artifact: String,
    pub keys: crate::site_access::VisitorKeys,
    pub rows: Vec<ClaxRows>,
    #[serde(default)]
    pub code: Option<SiteCode>,
    /// With the first copy the instance sends, the site sessions its own
    /// store made for the artifact before ([`first_sessions`]): its server
    /// takes them in only while it holds no copy ([`take_in`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<ClaxRows>,
}

/// Where artifacts' sites are served (see the module docs).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait SiteHost: Send + Sync {
    /// Whether this server's own store serves every artifact's site: then
    /// nothing is handed off, and the other calls are never made.
    fn served_here(&self) -> bool;

    /// Hands `copy` to artifact `aid`'s own server, which has taken it in
    /// when this returns `Ok`.
    async fn send(&self, aid: &ArtifactId, copy: SiteCopy) -> Result<()>;

    /// Erases everything artifact `aid`'s own server keeps (it was
    /// deleted).
    async fn erase(&self, aid: &ArtifactId) -> Result<()>;
}

/// This server's own store serves every site: nothing is handed off.
pub struct LocalSites;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SiteHost for LocalSites {
    fn served_here(&self) -> bool {
        true
    }

    async fn send(&self, _aid: &ArtifactId, _copy: SiteCopy) -> Result<()> {
        Ok(())
    }

    async fn erase(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }
}

/// Hands site code `code`, minted for `holder` bound to browser session
/// `browser` (its cookie's SHA-256), to artifact `aid`'s own server (see
/// the module docs): its app data moved first, the admission recorded,
/// then one [`SiteCopy`] of its rows, the holder's and the code's.
///
/// It runs on a task of its own: the hosts' calls are not `Send` on
/// wasm32, and once started it is seen through though its request gives
/// up.
///
/// # Errors
/// `NotFound` for a missing or deleted artifact; the stores', the app
/// data host's and the site host's. The code redeems nowhere then.
pub async fn hand_off(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    holder: Holder,
    browser: Option<String>,
    code: SiteCode,
) -> Result<()> {
    let (s, aid) = (s.clone(), aid.clone());
    clax_rt::spawn(async move { send_code(&s, &aid, holder, browser, code).await })
        .await
        .map_err(|_| CoreError::TaskFailed)?
}

/// Admits the holder of the hosted browser session whose cookie's SHA-256
/// is `session` to artifact `aid`'s own site
/// ([`clax_store::Store::clax_admit`]) as the instance decides an app host
/// room socket of `aid` for that session, which `aid`'s own server holds,
/// and sends that server the holder's rows, one at a time with the
/// artifact's other copies ([`Sends`]): a later sign-out, change of the
/// person's rights or revocation then reaches that server as for a code
/// handed off ([`SiteSync`]), and its room recheck closes the socket. The
/// session is read again with the admission, so one that stopped reading
/// `aid` before it is refused rather than missed. Nothing is done where
/// this server's own store serves every site.
///
/// # Errors
/// `NotFound` when the session has ended or no longer reads `aid`, or
/// `aid` was deleted: the socket is refused; the store's and the site
/// host's.
pub async fn admit_room(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    session: &str,
) -> Result<()> {
    if s.site_host.served_here() {
        return Ok(());
    }
    let _one = s.site_sends.hold(aid.as_str()).await;
    let (id, hash) = (aid.clone(), session.to_string());
    let rows = s
        .store
        .call(move |st| {
            if st.clax_deleted(&id)? {
                return Err(CoreError::NotFound);
            }
            let sv = st
                .browser_session_of_hash(&hash)?
                .ok_or(CoreError::NotFound)?;
            if !crate::hosted::session_reads(st, &sv, id.as_str())? {
                return Err(CoreError::NotFound);
            }
            let holder = if sv.owner {
                Holder::Owner
            } else if sv.member() {
                Holder::Person(sv.viewer.public_id.clone())
            } else if sv.guest {
                Holder::Guest(sv.viewer.public_id.clone())
            } else {
                return Err(CoreError::NotFound);
            };
            st.clax_admit(&id, &holder, Some(&hash))?;
            st.export_holder(&holder, Some(&hash))
        })
        .await?;
    let copy = SiteCopy {
        artifact: aid.as_str().to_string(),
        keys: s.visitor_keys(),
        rows: vec![rows],
        code: None,
        sessions: None,
    };
    s.site_host.send(aid, copy).await
}

/// [`hand_off`]'s work, on its task.
async fn send_code(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    holder: Holder,
    browser: Option<String>,
    code: SiteCode,
) -> Result<()> {
    let id = aid.clone();
    let moved = s.store.call(move |st| st.app_data_state(&id)).await?.moved;
    if !moved {
        // The move runs here, at the instance, which holds the rows: the
        // clax's own server never runs one (its app data host refuses an
        // import, `app_data_host::NoImport`).
        s.app_data
            .call(aid, clax_store::app_data::AppDataOp::FoldMark)
            .await?;
    }
    let _one = s.site_sends.hold(aid.as_str()).await;
    let id = aid.clone();
    let (rows, sessions) = s
        .store
        .call(move |st| {
            if st.clax_deleted(&id)? {
                return Err(CoreError::NotFound);
            }
            st.clax_admit(&id, &holder, browser.as_deref())?;
            let mut rows = vec![
                st.export_clax(&id)?,
                st.export_holder(&holder, browser.as_deref())?,
            ];
            let sessions = match first_sessions(st, &id)? {
                Some((sessions, holders)) => {
                    for a in holders {
                        rows.push(st.export_holder(&a.holder, a.browser_session.as_deref())?);
                    }
                    Some(sessions)
                }
                None => None,
            };
            Ok((rows, sessions))
        })
        .await?;
    let handed = sessions.is_some();
    let copy = SiteCopy {
        artifact: aid.as_str().to_string(),
        keys: s.visitor_keys(),
        rows,
        code: Some(code),
        sessions,
    };
    s.site_host.send(aid, copy).await?;
    sessions_handed(s, aid, handed).await
}

/// The site sessions the instance's own store made for artifact `aid` and
/// has not yet sent its own server ([`clax_store::Store::clax_sessions_handed`]),
/// with an admission recorded for each one's holder, so that later changes
/// to whose reading reach that server as for a code handed off
/// ([`hand_off`]): the rows to send, and those admissions. `None` once
/// they were sent.
#[allow(clippy::type_complexity)]
fn first_sessions(
    st: &clax_store::Store,
    aid: &ArtifactId,
) -> Result<Option<(ClaxRows, Vec<Admission>)>> {
    if st.clax_sessions_handed(aid)? {
        return Ok(None);
    }
    let (sessions, holders) = st.export_site_sessions(aid)?;
    let mut admitted = Vec::new();
    for (holder, browser) in holders {
        st.clax_admit(aid, &holder, browser.as_deref())?;
        admitted.push(Admission {
            artifact_id: aid.as_str().to_string(),
            holder,
            browser_session: browser,
            admitted_at: String::new(),
        });
    }
    Ok(Some((sessions, admitted)))
}

/// Records, once a copy that carried them was taken (`handed`), that
/// artifact `aid`'s own server holds the site sessions the instance made
/// for it: no later copy carries them.
async fn sessions_handed(s: &crate::state::AppState, aid: &ArtifactId, handed: bool) -> Result<()> {
    if !handed {
        return Ok(());
    }
    let id = aid.clone();
    s.store.call(move |st| st.clax_sessions_hand(&id)).await
}

/// Moves live artifact `aid`'s app data to its own store, when it has not
/// moved, before a copy whose server reads it is sent: that server never
/// moves it (its app data host refuses an import,
/// `app_data_host::NoImport`). A move that fails is logged, and the
/// artifact left due ([`Sends::again`]), so it is tried again before a copy
/// sent soon: until then that server refuses every document call. Whether
/// the app data has moved, or need not.
async fn move_app_data(s: &crate::state::AppState, aid: &ArtifactId) -> bool {
    let id = aid.clone();
    let due = s
        .store
        .call(move |st| Ok(st.get_artifact(&id)?.is_some() && !st.app_data_state(&id)?.moved))
        .await;
    match due {
        Ok(true) => {
            if let Err(e) = s
                .app_data
                .call(aid, clax_store::app_data::AppDataOp::FoldMark)
                .await
            {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's app data did not move before its copy");
                s.site_sends.again(aid.as_str());
                return false;
            }
            true
        }
        Ok(false) => true,
        Err(e) => {
            tracing::warn!(artifact = aid.as_str(), error = %e, "whether an artifact's app data moved was not read");
            s.site_sends.again(aid.as_str());
            false
        }
    }
}

/// What a [`SiteSync`] has to do: send these artifacts their copies (with
/// `all`, every admitted artifact, and another pass over every artifact),
/// send these holders' rows where they were admitted, and erase the
/// artifacts deleted.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Due {
    pub all: bool,
    pub artifacts: BTreeSet<String>,
    pub holders: BTreeSet<AccessOf>,
    pub deleted: BTreeSet<String>,
}

impl Due {
    fn is_empty(&self) -> bool {
        !self.all && self.artifacts.is_empty() && self.holders.is_empty() && self.deleted.is_empty()
    }

    fn merge(&mut self, other: Due) {
        self.all |= other.all;
        self.artifacts.extend(other.artifacts);
        self.holders.extend(other.holders);
        self.deleted.extend(other.deleted);
    }
}

/// The copies being sent, one at a time per artifact ([`Sends::hold`]):
/// a copy is read and sent while its artifact is held, so one read later
/// never arrives at the artifact's server before one read earlier. It also
/// keeps the artifacts whose copy is to be sent again though no event made
/// them due ([`Sends::again`]: a pull whose send failed, a copy sent
/// before its app data moved), which [`SiteSync`] takes as due.
#[derive(Default)]
pub struct Sends {
    held: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    again: Mutex<BTreeSet<String>>,
}

/// Artifact `aid` held for one send ([`Sends::hold`]), let go when dropped.
pub struct Held<'a> {
    sends: &'a Sends,
    aid: String,
    guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Sends {
    fn lock_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_again(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.again.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes artifact `aid`'s copy due again ([`SiteSync::flush`] sends it).
    pub fn again(&self, aid: &str) {
        self.lock_again().insert(aid.to_string());
    }

    /// Holds artifact `aid` once no other send holds it.
    pub async fn hold(&self, aid: &str) -> Held<'_> {
        let lock = self.lock_map().entry(aid.to_string()).or_default().clone();
        let guard = lock.lock_owned().await;
        Held {
            sends: self,
            aid: aid.to_string(),
            guard: Some(guard),
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut map = self.sends.lock_map();
        // Nobody else holds or waits for it: the map forgets it.
        if map
            .get(&self.aid)
            .is_some_and(|l| Arc::strong_count(l) == 1)
        {
            map.remove(&self.aid);
        }
    }
}

/// Keeps every artifact's own server in step with the instance (see the
/// module docs). It hears the instance's events from when it is made.
pub struct SiteSync {
    rx: Mutex<tokio::sync::broadcast::Receiver<clax_core::events::Stamped>>,
    /// The state's sends, whose artifacts due again are taken as due.
    sends: Arc<Sends>,
    /// What is due and not yet sent: what a failed send left.
    due: Mutex<Due>,
    /// Whether a pass over every artifact runs, as last read or written;
    /// `None` before the store was read.
    passing: Mutex<Option<bool>>,
}

impl SiteSync {
    /// A sync of `s`'s artifacts, hearing its events from now.
    pub fn new(s: &crate::state::AppState) -> SiteSync {
        SiteSync {
            rx: Mutex::new(s.events.subscribe()),
            sends: s.site_sends.clone(),
            due: Mutex::new(Due::default()),
            passing: Mutex::new(None),
        }
    }

    /// What event `e` makes due: a new version (a new artifact's first
    /// among them), the artifact deleted, its site opened or closed, who
    /// may read it (`Access` naming it; naming none, the holders it names:
    /// a person removed, their rights changed, a browser session ended),
    /// its approved declaration, its tags (a tag of the list changed: the
    /// artifacts carrying it), its Comments switch, and any other change
    /// to the rows its site reads (`SiteRows`: its metadata, its assets,
    /// an app bundle or install, a share added or changed, a live page
    /// re-keyed or merged away),
    /// however the write arrived (a request, a tool call on `/mcp`, a
    /// site request the instance was handed). These are what the site
    /// routes and the page runtime read of the copy, and what a site room
    /// socket checks again on.
    pub fn hear(e: &Event, due: &mut Due) {
        match e {
            Event::ArtifactDeleted { artifact_id } => {
                due.deleted.insert(artifact_id.clone());
            }
            Event::Version { artifact_id, .. }
            | Event::SiteAccess { artifact_id, .. }
            | Event::SiteRows { artifact_id }
            | Event::Permissions { artifact_id }
            | Event::Comments { artifact_id, .. }
            | Event::Access {
                artifact_id: Some(artifact_id),
                ..
            } => {
                due.artifacts.insert(artifact_id.clone());
            }
            Event::Access {
                artifact_id: None,
                of,
            } => due.holders.extend(of.iter().cloned()),
            Event::Tags {
                artifact_id,
                carriers,
            } => {
                due.artifacts.extend(artifact_id.iter().cloned());
                due.artifacts.extend(carriers.iter().cloned());
            }
            _ => {}
        }
    }

    fn lock_due(&self) -> std::sync::MutexGuard<'_, Due> {
        self.due.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_passing(&self) -> std::sync::MutexGuard<'_, Option<bool>> {
        self.passing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a send failed and is still due: the host comes back soon.
    pub fn behind(&self) -> bool {
        !self.lock_due().is_empty() || !self.sends.lock_again().is_empty()
    }

    /// What the events heard since the last flush made due, with what a
    /// failed send left; a receiver that fell behind makes every admitted artifact due,
    /// and another pass.
    fn take(&self) -> Due {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut due = std::mem::take(&mut *self.lock_due());
        due.artifacts
            .extend(std::mem::take(&mut *self.sends.lock_again()));
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match rx.try_recv() {
                Ok(e) => Self::hear(&e.event, &mut due),
                Err(TryRecvError::Lagged(_)) => due.all = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        due
    }

    /// Sends what is due to the artifacts' own servers and erases the
    /// deleted ones'; what fails stays due for the next flush
    /// ([`SiteSync::behind`]).
    pub async fn flush(&self, s: &crate::state::AppState) {
        if !s.site_host.served_here() {
            let due = self.take();
            if !due.is_empty() {
                if due.all {
                    match s.store.call(|st| st.clax_sync_restart()).await {
                        Ok(()) => *self.lock_passing() = Some(true),
                        Err(e) => {
                            tracing::warn!(error = %e, "another pass over every artifact was not started")
                        }
                    }
                }
                let left = send_due(s, due).await;
                self.lock_due().merge(left);
            }
        } else {
            // Nothing is handed off: what is heard is dropped.
            drop(self.take());
        }
    }

    /// Whether a pass over every artifact is due ([`SiteSync::pass`]): the
    /// host wants its alarm soon while it is. Reads the store once, then
    /// what the pass last wrote.
    pub async fn passing(&self, s: &crate::state::AppState) -> bool {
        if s.site_host.served_here() {
            return false;
        }
        if let Some(p) = *self.lock_passing() {
            return p;
        }
        match s.store.call(|st| st.clax_sync_state()).await {
            Ok(state) => {
                let p = state.after.is_some();
                *self.lock_passing() = Some(p);
                p
            }
            // Unknown: the alarm comes back and reads again.
            Err(_) => true,
        }
    }

    /// Sends the next batch of at most `limit` artifacts of the running
    /// pass their copies (each with its admitted holders'), in ID order,
    /// and records how far it got; the pass ends, recorded, once a batch
    /// reaches the last artifact. A send that fails stops the batch where
    /// it is, and the next call resumes there. Whether the pass still runs.
    pub async fn pass(&self, s: &crate::state::AppState, limit: usize) -> bool {
        if !self.passing(s).await {
            return false;
        }
        let read = s
            .store
            .call(move |st| {
                let at = st.clax_sync_state()?.after;
                Ok(match at {
                    Some(after) => {
                        let batch = st.clax_sync_batch(&after, limit)?;
                        Some((after, batch))
                    }
                    None => None,
                })
            })
            .await;
        let (mut after, batch) = match read {
            Ok(Some(b)) => b,
            Ok(None) => {
                *self.lock_passing() = Some(false);
                return false;
            }
            Err(e) => {
                tracing::warn!(error = %e, "the pass over every artifact was not read");
                return true;
            }
        };
        let whole = batch.len() < limit;
        let mut stopped = false;
        for aid in batch {
            let id = aid.clone();
            let admitted = s
                .store
                .call(move |st| st.clax_admissions(Some(&[id])))
                .await;
            let sent = match admitted {
                Ok(list) => resend(s, &aid, list).await,
                Err(e) => Err(e),
            };
            if let Err(e) = sent {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's copy was not sent; the pass resumes there");
                stopped = true;
                break;
            }
            after = aid;
        }
        let recorded = if whole && !stopped {
            s.store.call(|st| st.clax_sync_finish()).await
        } else {
            s.store.call(move |st| st.clax_sync_advance(&after)).await
        };
        let running = !(whole && !stopped && recorded.is_ok());
        if let Err(e) = recorded {
            tracing::warn!(error = %e, "the pass's progress was not recorded");
        }
        *self.lock_passing() = Some(running);
        running
    }
}

/// What the instance answers a clax's server that holds no copy and asks
/// for one ([`pull`]): whether the artifact exists, its copy then sent to
/// that server by the ordinary path, and whether a pass has sent every
/// artifact its copy (so a server with none may take its artifact for one
/// that does not exist without asking).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pulled {
    pub found: bool,
    pub complete: bool,
}

/// Artifact `aid`'s own server asks for its copy: sends it, with its
/// admitted holders' rows, as [`SiteSync`] sends any copy (one at a time
/// per artifact, [`Sends`], so a pull read before a later change never
/// arrives after it), unless the instance holds no row of it or it was
/// deleted (then `found` is false).
///
/// # Errors
/// The store's and the site host's: the copy is left due
/// ([`Sends::again`]), so the instance's next flush sends it.
pub async fn pull(s: &crate::state::AppState, aid: &ArtifactId) -> Result<Pulled> {
    let complete = s
        .store
        .call(|st| st.clax_sync_state())
        .await?
        .complete_at
        .is_some();
    let id = aid.as_str().to_string();
    let list = s
        .store
        .call(move |st| st.clax_admissions(Some(&[id])))
        .await?;
    let found = match send_rows(s, aid.as_str(), list, true).await {
        Ok(found) => found,
        Err(e) => {
            s.site_sends.again(aid.as_str());
            return Err(e);
        }
    };
    Ok(Pulled { found, complete })
}

/// Sends `due` (see [`SiteSync::flush`]); what is left due.
async fn send_due(s: &crate::state::AppState, due: Due) -> Due {
    let mut left = Due::default();
    for aid in &due.deleted {
        let Ok(id) = ArtifactId::parse(aid) else {
            continue;
        };
        let forget = aid.clone();
        // After every copy read before it, as copies are sent ([`Sends`]).
        let _one = s.site_sends.hold(aid).await;
        let erased = match s.site_host.erase(&id).await {
            Ok(()) => s.store.call(move |st| st.clax_forget(&forget)).await,
            Err(e) => Err(e),
        };
        if let Err(e) = erased {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a deleted artifact's own site was not erased");
            left.deleted.insert(aid.clone());
        }
    }
    let mut wanted: BTreeSet<String> = due
        .artifacts
        .iter()
        .filter(|a| !due.deleted.contains(*a))
        .cloned()
        .collect();
    if due.all {
        // Every admitted artifact at once, for its holders; the pass sends
        // the rest.
        match s.store.call(|st| st.clax_admissions(None)).await {
            Ok(all) => wanted.extend(all.into_iter().map(|a| a.artifact_id)),
            Err(e) => {
                tracing::warn!(error = %e, "the admitted artifacts were not read");
                left.all = true;
            }
        }
    }
    if !due.holders.is_empty() {
        // Whose reading changed: their rows where they were admitted, and
        // a person's own admitted artifacts whole (what others read of
        // them follows their maker).
        let holders: Vec<AccessOf> = due.holders.iter().cloned().collect();
        let read = s
            .store
            .call(move |st| {
                let mut by: BTreeMap<String, Vec<Admission>> = BTreeMap::new();
                let mut whole = BTreeSet::new();
                for h in &holders {
                    let list = match h {
                        AccessOf::Person(pid) => {
                            whole.extend(st.clax_admitted_made_by(pid)?);
                            st.clax_admissions_of_person(pid)?
                        }
                        AccessOf::Browser(sha) => st.clax_admissions_of_browser(sha)?,
                    };
                    for a in list {
                        by.entry(a.artifact_id.clone()).or_default().push(a);
                    }
                }
                Ok((by, whole))
            })
            .await;
        match read {
            Ok((by, whole)) => {
                wanted.extend(whole.into_iter().filter(|a| !due.deleted.contains(a)));
                for (aid, list) in by {
                    if wanted.contains(&aid) || due.deleted.contains(&aid) {
                        continue;
                    }
                    if let Err(e) = send_rows(s, &aid, list, false).await {
                        tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not sent its holders' rows");
                        left.artifacts.insert(aid);
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "the admissions of whose reading changed were not read");
                left.holders = due.holders;
            }
        }
    }
    for aid in wanted {
        let id = aid.clone();
        let sent = match s
            .store
            .call(move |st| st.clax_admissions(Some(&[id])))
            .await
        {
            Ok(list) => resend(s, &aid, list).await,
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not brought up to date");
            left.artifacts.insert(aid);
        }
    }
    left
}

/// Sends artifact `aid`'s rows and those of its admitted holders `list`
/// to its own server, then forgets each admission whose browser session
/// the instance no longer holds (its holder's site sessions ended with it
/// there too). An artifact the instance does not hold is sent nothing:
/// one it held and purged, with admissions left, is erased there.
async fn resend(s: &crate::state::AppState, aid: &str, list: Vec<Admission>) -> Result<()> {
    send_rows(s, aid, list, true).await.map(drop)
}

/// [`resend`], with the artifact's own rows only when `whole`: without
/// them, the holders' rows alone are sent (their reading changed, the
/// artifact did not). Whether the instance holds the artifact (and so
/// sent something). A deleted artifact is sent nothing: its server is
/// erased (again: an erase is idempotent) and its admissions forgotten,
/// so nothing about it is left due.
async fn send_rows(
    s: &crate::state::AppState,
    aid: &str,
    list: Vec<Admission>,
    whole: bool,
) -> Result<bool> {
    let id = ArtifactId::parse(aid).map_err(|_| CoreError::NotFound)?;
    if whole {
        // A move that failed leaves the artifact due again; the copy goes
        // now all the same.
        let _ = move_app_data(s, &id).await;
    }
    let _one = s.site_sends.hold(aid).await;
    let lookup = id.clone();
    let admitted = !list.is_empty();
    let read = s
        .store
        .call(move |st| {
            if st.clax_deleted(&lookup)? {
                return Ok(None);
            }
            let mut list = list;
            let mut rows = if whole {
                vec![st.export_clax(&lookup)?]
            } else {
                Vec::new()
            };
            let sessions = match whole.then(|| first_sessions(st, &lookup)).transpose()? {
                Some(Some((sessions, holders))) => {
                    list.extend(holders);
                    Some(sessions)
                }
                _ => None,
            };
            let mut ended = Vec::new();
            let mut seen = BTreeSet::new();
            for a in list {
                let key = (format!("{:?}", a.holder), a.browser_session.clone());
                if !seen.insert(key) {
                    continue;
                }
                let held = st.export_holder(&a.holder, a.browser_session.as_deref())?;
                let gone = a.browser_session.is_some()
                    && held
                        .tables
                        .iter()
                        .any(|t| t.table == "browser_sessions" && t.rows.is_empty());
                if gone {
                    ended.push(a);
                }
                rows.push(held);
            }
            Ok(Some((rows, ended, sessions)))
        })
        .await;
    let (rows, ended, sessions) = match read {
        Ok(Some(r)) => r,
        Ok(None) => {
            s.site_host.erase(&id).await?;
            let forget = aid.to_string();
            s.store.call(move |st| st.clax_forget(&forget)).await?;
            return Ok(false);
        }
        Err(CoreError::NotFound) if admitted => {
            s.site_host.erase(&id).await?;
            let forget = aid.to_string();
            s.store.call(move |st| st.clax_forget(&forget)).await?;
            return Ok(false);
        }
        // Never made (a request naming an ID no artifact has), or gone
        // with nothing admitted: no object to make or erase.
        Err(CoreError::NotFound) => return Ok(false),
        Err(e) => return Err(e),
    };
    let handed = sessions.is_some();
    let copy = SiteCopy {
        artifact: aid.to_string(),
        keys: s.visitor_keys(),
        rows,
        code: None,
        sessions,
    };
    s.site_host.send(&id, copy).await?;
    sessions_handed(s, &id, handed).await?;
    if !ended.is_empty() {
        s.store
            .call(move |st| {
                for a in &ended {
                    st.clax_forget_admission(a)?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(true)
}

/// Whether `copy` carries its artifact's own row (`artifacts`).
pub fn carries_artifact(copy: &SiteCopy) -> bool {
    copy.rows.iter().any(|r| {
        r.tables
            .iter()
            .any(|t| t.table == "artifacts" && !t.rows.is_empty())
    })
}

/// Takes `copy` in on an artifact's own server `s` (see the module docs):
/// its rows imported in order and its code kept, then the live page set
/// brought in step and the server's own room sockets told to check again
/// (`Access` naming the artifact, and `SiteAccess` with whether its site
/// is open to the world, which closes visitors' sockets of a site closed).
///
/// A server that holds no copy of the artifact takes as its first only a
/// copy that carries the artifact's own row: a copy of holders' rows alone
/// ([`admit_room`]'s, or a change of whose reading) is refused, imports
/// nothing, and is sent again.
///
/// # Errors
/// `invalid` for a code of another artifact than the copy's, or a first
/// copy without the artifact's row; the store's.
pub async fn take_in(s: &crate::state::AppState, copy: SiteCopy) -> Result<()> {
    let aid = ArtifactId::parse(&copy.artifact)
        .map_err(|_| CoreError::invalid("clax_rows", "not an artifact ID"))?;
    if copy
        .code
        .as_ref()
        .is_some_and(|c| c.artifact_id != copy.artifact)
    {
        return Err(CoreError::invalid(
            "clax_rows",
            "a site code of another artifact",
        ));
    }
    let id = aid.clone();
    let (live, world) = s
        .store
        .call(move |st| {
            // The sessions the instance made, taken in once: a copy after
            // the first never brings back one this server since ended.
            let first = !st.clax_holds(&id)?;
            if first && !carries_artifact(&copy) {
                return Err(CoreError::invalid(
                    "clax_rows",
                    "a first copy that carries no row of its artifact",
                ));
            }
            for rows in &copy.rows {
                st.import_clax(rows)?;
            }
            if let Some(sessions) = copy.sessions.as_ref().filter(|_| first) {
                st.import_clax(sessions)?;
            }
            if let Some(code) = &copy.code {
                st.site_code_put(code)?;
            }
            Ok((st.live_origin(&id)?, st.site_open_to_world(&id)?))
        })
        .await?;
    match live {
        Some(origin) => s.live_ids.insert(aid.as_str(), &origin),
        None => s.live_ids.remove(aid.as_str()),
    }
    s.events.publish(Event::Access {
        artifact_id: Some(aid.as_str().to_string()),
        of: Vec::new(),
    });
    s.events.publish(Event::SiteAccess {
        artifact_id: aid.as_str().to_string(),
        world,
    });
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn due_of(events: &[Event]) -> Due {
        let mut due = Due::default();
        for e in events {
            SiteSync::hear(e, &mut due);
        }
        due
    }

    #[test]
    fn what_the_site_reads_makes_its_artifact_due() {
        let a = "abcdefghjkmn".to_string();
        let due = due_of(&[
            Event::Version {
                artifact_id: a.clone(),
                n: 2,
                by_page: false,
                title: None,
                at: None,
            },
            Event::SiteAccess {
                artifact_id: "bcdefghjkmnp".into(),
                world: true,
            },
            Event::Permissions {
                artifact_id: "cdefghjkmnpq".into(),
            },
            Event::Comments {
                artifact_id: "defghjkmnpqr".into(),
                comments: false,
            },
            Event::Access {
                artifact_id: Some("efghjkmnpqrs".into()),
                of: Vec::new(),
            },
            Event::Tags {
                artifact_id: None,
                carriers: vec!["fghjkmnpqrst".into()],
            },
            Event::ArtifactDeleted {
                artifact_id: "ghjkmnpqrstv".into(),
            },
            Event::Agents { artifacts: vec![a] },
        ]);
        assert!(!due.all);
        assert_eq!(
            due.artifacts.into_iter().collect::<Vec<_>>(),
            [
                "abcdefghjkmn",
                "bcdefghjkmnp",
                "cdefghjkmnpq",
                "defghjkmnpqr",
                "efghjkmnpqrs",
                "fghjkmnpqrst"
            ]
        );
        assert_eq!(
            due.deleted.into_iter().collect::<Vec<_>>(),
            ["ghjkmnpqrstv"]
        );
        // At no artifact: whose reading changed, never every artifact.
        let of = vec![
            AccessOf::Person("u_ann".into()),
            AccessOf::Browser("sha".into()),
        ];
        let due = due_of(&[Event::Access {
            artifact_id: None,
            of: of.clone(),
        }]);
        assert!(!due.all && due.artifacts.is_empty());
        assert_eq!(due.holders.into_iter().collect::<Vec<_>>(), of);
        let none = due_of(&[Event::Access {
            artifact_id: None,
            of: Vec::new(),
        }]);
        assert_eq!(none, Due::default(), "an agent's rights alone: nothing");
    }
}
