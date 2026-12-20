//! What a clax's own server (each artifact's object serving its site,
//! [`crate::site_host`]) tells or hands the instance, and what the
//! instance does with it. The instance stays the system of record; the
//! clax's server serves its site from a copy of its rows, and three things
//! cross back:
//!
//! - **Documents and threads changed** ([`DocsChanged`]): after a site
//!   request whose page changed its artifact's documents, or a request
//!   that wrote its threads at the clax's shell object (which holds them,
//!   [`clax_store::thread_rows`]), before its answer leaves, the clax's
//!   server sends what it heard on its own bus ([`DocsHeard`], [`Heard`]):
//!   each document change's path, version and who may hear of it
//!   ([`clax_store::docs::DocChange`]), never a document's content; and
//!   each thread event as its bus carried it ([`ThreadEvent`]: a thread's
//!   view, a comment, a resolve, a delete). The instance
//!   ([`docs_changed`]) publishes each on its own bus as an event of that
//!   artifact (`Event::Doc`, or the thread event's), so the shell and
//!   other views hear of it, and makes up its history's copies of the
//!   audit records the artifact's own store kept of the document changes
//!   ([`crate::app_data_host::AppDataHost::catch_up_audit`]): the clax's
//!   server keeps none of its own
//!   ([`crate::app_data_host::MovingAppData::without_audit`]).
//! - **Page views** ([`crate::analytics::ViewBatch`]): counted in the
//!   clax's server, handed to the instance in batches from its alarm, each
//!   batch named so the instance adds it once however often it is sent
//!   ([`crate::analytics::take_views`]).
//! - **Site requests it cannot answer** ([`InstanceLink`]): an asset
//!   uploaded or deleted by a page, whose quota and record are the
//!   instance's, and a holder's read of its artifact through the page
//!   runtime (`/_clax/api/artifact`), whose answer is the public host's
//!   `GET /api/artifacts/<ID>` for that holder and reads what no copy
//!   carries: the instance's memory (its agents' working list, whether
//!   each agent is woken by a comment) and rows of every kind (its threads'
//!   participants and the reader's attention, its versions' agents, a
//!   fork's source and count, a maker's card, a join's fields)
//!   ([`handed`]). A world visitor's read of it is the clax's own: its
//!   answer, `{artifact: {id, title, current_version, capabilities}}`,
//!   reads the artifact's row and its approved declaration alone, which
//!   the copy carries. The clax's server decides who calls
//!   (its site's access check) and hands the request over with that
//!   caller ([`WireSiteCaller`]); the instance serves it as its own site
//!   host would for that caller (`HandedCaller`, checked again there).
//!   These are the only site requests that reach the instance per request;
//!   the rest are the clax's alone.
//! - **Drafts** ([`InstanceLink::drafts`]): an agent's draft revisions
//!   live in the instance's memory; it sends each artifact's own server
//!   that artifact's live drafts whenever they change
//!   ([`crate::site_host::push_drafts`]), and the server holds them in
//!   memory alone. A server asks for them once in its life, at its first
//!   draft request, since a server built after the last change holds none;
//!   then it serves `/_clax/draft/…` itself. Only when that ask fails is a
//!   draft's file handed over ([`handed`]).
//!
//! What is sent and fails is kept ([`ClaxOutbox`]) and sent again from the
//! clax's alarm; a failure never fails the page's own request.
//!
//! # Trust
//!
//! Only objects of the same deployment reach these calls (the Worker
//! refuses its internal hosts from outside). Each call names one artifact,
//! the one the clax's server holds, and nothing it carries reaches past
//! that artifact: a document change or a thread event carries no artifact
//! of its own and is published as the call's; a view batch's sums are recorded as the call's
//! artifact's; a handed request is served on the call's artifact's site
//! host alone (one naming another's site is refused), as a caller who
//! reads that artifact now by the instance's own rows (a holder who does
//! not, or a visitor of a site closed to the world, is refused). What a
//! clax's server says can change, at most, its own artifact's documents'
//! and threads' notifications, view counts and assets, as its site's
//! callers could.

use crate::site_access::SiteCaller;
use clax_core::{ArtifactId, Event, Result};
use clax_store::docs::DocChange;
use clax_store::site_sessions::Holder;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// A clax's server's message that a request changed its artifact's
/// documents or threads (see the module docs).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocsChanged {
    pub changes: Vec<Heard>,
}

/// One change a clax's server heard on its own bus for the instance's
/// (see the module docs): a document change, or a thread event. A
/// document change crosses as it always did, so what a server kept before
/// thread events crossed reads back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Heard {
    Thread { thread_event: ThreadEvent },
    Doc(DocChange),
}

impl Heard {
    /// The document change it is, if one.
    pub fn doc(&self) -> Option<&DocChange> {
        match self {
            Heard::Doc(d) => Some(d),
            Heard::Thread { .. } => None,
        }
    }
}

/// A thread event of a clax's own bus as it crosses to the instance: the
/// event without its artifact, which is the call's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadEvent {
    Thread {
        thread: serde_json::Value,
    },
    Comment {
        thread_id: String,
        comment: serde_json::Value,
    },
    ThreadResolved {
        thread_id: String,
        resolved_by: String,
        resolved_at: String,
    },
    ThreadDeleted {
        thread_id: String,
    },
}

impl ThreadEvent {
    /// `e` as it crosses, when it is a thread event of artifact `aid`.
    pub fn of(e: &Event, aid: &str) -> Option<ThreadEvent> {
        Some(match e {
            Event::Thread {
                artifact_id,
                thread,
            } if artifact_id == aid => ThreadEvent::Thread {
                thread: thread.clone(),
            },
            Event::Comment {
                artifact_id,
                thread_id,
                comment,
            } if artifact_id == aid => ThreadEvent::Comment {
                thread_id: thread_id.clone(),
                comment: comment.clone(),
            },
            Event::ThreadResolved {
                artifact_id,
                thread_id,
                resolved_by,
                resolved_at,
            } if artifact_id == aid => ThreadEvent::ThreadResolved {
                thread_id: thread_id.clone(),
                resolved_by: resolved_by.clone(),
                resolved_at: resolved_at.clone(),
            },
            Event::ThreadDeleted {
                artifact_id,
                thread_id,
                moved: false,
            } if artifact_id == aid => ThreadEvent::ThreadDeleted {
                thread_id: thread_id.clone(),
            },
            _ => return None,
        })
    }

    /// The event of artifact `aid` it was.
    pub fn event(self, aid: &str) -> Event {
        let artifact_id = aid.to_string();
        match self {
            ThreadEvent::Thread { thread } => Event::Thread {
                artifact_id,
                thread,
            },
            ThreadEvent::Comment { thread_id, comment } => Event::Comment {
                artifact_id,
                thread_id,
                comment,
            },
            ThreadEvent::ThreadResolved {
                thread_id,
                resolved_by,
                resolved_at,
            } => Event::ThreadResolved {
                artifact_id,
                thread_id,
                resolved_by,
                resolved_at,
            },
            ThreadEvent::ThreadDeleted { thread_id } => Event::ThreadDeleted {
                artifact_id,
                thread_id,
                moved: false,
            },
        }
    }
}

/// What a clax's server has to send the instance and has not yet: the
/// document changes and thread events, and the view batches of its
/// artifact. It survives a failed send, and the host keeps it across a
/// restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaxOutbox {
    #[serde(default)]
    pub docs: Vec<Heard>,
    #[serde(default)]
    pub views: Vec<crate::analytics::ViewBatch>,
}

impl ClaxOutbox {
    /// Whether nothing waits.
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty() && self.views.is_empty()
    }
}

/// A clax's server's way to the instance for what its [`Outbox`] sends.
#[allow(async_fn_in_trait)]
pub trait OutboxLink {
    /// Tells the instance of `changes` ([`DocsChanged`]); `Ok` once it
    /// took them.
    async fn docs(&self, changes: &[Heard]) -> std::result::Result<(), String>;

    /// Hands the instance `batches` ([`crate::analytics::take_views`]);
    /// its answer once it took them.
    async fn views(
        &self,
        batches: &[crate::analytics::ViewBatch],
    ) -> std::result::Result<ViewsTaken, String>;
}

/// Where an [`Outbox`] keeps what waits, so it outlives the process.
#[allow(async_fn_in_trait)]
pub trait OutboxKeep {
    /// The document changes and thread events kept, in order.
    fn load_docs(&self) -> Vec<Heard>;
    /// Keeps `docs` as the document changes and thread events that wait,
    /// in place of those kept before.
    fn keep_docs(&self, docs: &[Heard]);
    /// The oldest `limit` view batches that wait, oldest first.
    async fn views_out(&self, limit: usize) -> Vec<crate::analytics::ViewBatch>;
    /// Forgets the view batches named `names`: the instance answered them.
    async fn views_done(&self, names: &[String]);
}

/// The instance's answer to a clax's view batches
/// ([`crate::analytics::take_views`]): how many it took in now, and the
/// names of those it refused as malformed, which are never sent again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewsTaken {
    pub taken: usize,
    #[serde(default)]
    pub refused: Vec<String>,
}

/// What a clax's server has for the instance and sends it ([`Outbox::tell`]):
/// its document changes, kept in order, and its view batches, kept by an
/// [`OutboxKeep`]. One send runs at a time: a caller that comes while one
/// runs keeps what it brings, then waits its turn and sends what is left,
/// so nothing is sent twice by two callers and nothing one adds is lost
/// to another's answer. What a send delivered is forgotten by position
/// (each change's place in the order it was added) and by batch name,
/// never by what a caller read before it awaited. Failed sends are tried
/// again from the host's alarm, later after each failure in a row
/// ([`Outbox::retry_in`]).
#[derive(Default)]
pub struct Outbox {
    inner: Mutex<OutboxInner>,
    turn: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct OutboxInner {
    /// The document changes that wait, each with its place; `None` until
    /// read from the keep.
    docs: Option<Vec<(u64, Heard)>>,
    /// The place the next change added takes.
    next: u64,
    /// Whether view batches may wait: set as they are added, cleared once
    /// a send found none left.
    views: bool,
    /// Failed sends in a row.
    failures: u32,
    /// Sends begun outside the host's alarm and not yet done
    /// ([`Outbox::sending`]).
    sending: u32,
}

/// The most view batches one call hands the instance; more wait for the
/// next call.
pub const VIEW_BATCHES_PER_CALL: usize = 16;
/// The most document changes kept for the instance; past it the oldest are
/// dropped, logged: whoever was not told of them reads the documents
/// again at its next reconnect or reload.
pub const DOCS_KEPT: usize = 10_000;
/// The wait after the first failed send in a row; each further failure
/// doubles it, up to [`RETRY_MAX`].
pub const RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(5);
/// The longest wait between failed sends.
pub const RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(600);

impl OutboxInner {
    fn docs(&mut self, keep: &impl OutboxKeep) -> &mut Vec<(u64, Heard)> {
        if self.docs.is_none() {
            let loaded = keep.load_docs();
            let mut docs = Vec::with_capacity(loaded.len());
            for d in loaded {
                docs.push((self.next, d));
                self.next += 1;
            }
            self.docs = Some(docs);
        }
        self.docs.get_or_insert_with(Vec::new)
    }

    fn keep(&self, keep: &impl OutboxKeep) {
        let docs: Vec<Heard> = self.docs.iter().flatten().map(|(_, d)| d.clone()).collect();
        keep.keep_docs(&docs);
    }
}

impl Outbox {
    fn lock(&self) -> std::sync::MutexGuard<'_, OutboxInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forgets what waits in memory (the keep was emptied).
    pub fn forget(&self) {
        let mut g = self.lock();
        g.docs = None;
        g.views = false;
        g.failures = 0;
    }

    /// Adds `changes` after the document changes that wait, and keeps
    /// them; past [`DOCS_KEPT`] the oldest are dropped, logged.
    pub fn add_docs(&self, keep: &impl OutboxKeep, changes: Vec<Heard>) {
        if changes.is_empty() {
            return;
        }
        let mut g = self.lock();
        let mut next = g.next;
        let docs = g.docs(keep);
        for c in changes {
            docs.push((next, c));
            next += 1;
        }
        let over = docs.len().saturating_sub(DOCS_KEPT);
        if over > 0 {
            docs.drain(..over);
            tracing::warn!(
                dropped = over,
                "a clax's document changes waited past the cap: the oldest are not told to the instance; its views read the documents again at their next reconnect or reload"
            );
        }
        g.next = next;
        g.keep(keep);
    }

    /// Notes that view batches were added to the keep
    /// ([`crate::analytics::Analytics::take_handed_out`]).
    pub fn views_added(&self) {
        self.lock().views = true;
    }

    /// Whether something waits for the instance.
    pub fn waiting(&self) -> bool {
        let g = self.lock();
        g.views || g.docs.as_ref().is_some_and(|d| !d.is_empty())
    }

    /// Notes that a send of what waits begins outside the host's alarm, on
    /// a task of its own; [`Outbox::sent`] when it is done.
    pub fn sending(&self) {
        let mut g = self.lock();
        g.sending = g.sending.saturating_add(1);
    }

    /// Notes that a send [`Outbox::sending`] noted is done.
    pub fn sent(&self) {
        let mut g = self.lock();
        g.sending = g.sending.saturating_sub(1);
    }

    /// Whether the host wants its alarm for what waits: view batches,
    /// which its alarm alone sends, or document changes that a send failed
    /// or that no send under way carries. A document change a send under
    /// way delivers wants none.
    pub fn due(&self) -> bool {
        let g = self.lock();
        g.views
            || (g.docs.as_ref().is_some_and(|d| !d.is_empty())
                && (g.failures > 0 || g.sending == 0))
    }

    /// How long the host waits before it tries again while something
    /// waits: `None` after a send that did not fail; after `n` failures in
    /// a row, [`RETRY_FIRST`] doubled `n - 1` times, at most [`RETRY_MAX`].
    pub fn retry_in(&self) -> Option<std::time::Duration> {
        let n = self.lock().failures;
        if n == 0 {
            return None;
        }
        let doubled = RETRY_FIRST.saturating_mul(1u32 << (n - 1).min(16));
        Some(doubled.min(RETRY_MAX))
    }

    /// Adds `heard` and sends what waits: the document changes, and, with
    /// `with_views`, at most [`VIEW_BATCHES_PER_CALL`] view batches, the
    /// oldest. What the instance took is forgotten, here and in the keep;
    /// a batch it refused is dropped, logged; what failed stays for the
    /// next send.
    pub async fn tell(
        &self,
        link: &impl OutboxLink,
        keep: &impl OutboxKeep,
        heard: Vec<Heard>,
        with_views: bool,
    ) {
        self.add_docs(keep, heard);
        let _turn = self.turn.lock().await;
        let mut tried = false;
        let mut failed = false;
        let sent: Vec<(u64, Heard)> = self.lock().docs(keep).clone();
        if let Some((last, _)) = sent.last() {
            tried = true;
            let changes: Vec<Heard> = sent.iter().map(|(_, d)| d.clone()).collect();
            match link.docs(&changes).await {
                Ok(()) => {
                    let mut g = self.lock();
                    g.docs(keep).retain(|(at, _)| at > last);
                    g.keep(keep);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "the instance was not told of a clax's document changes");
                    failed = true;
                }
            }
        }
        if with_views {
            let batches = keep.views_out(VIEW_BATCHES_PER_CALL).await;
            if batches.is_empty() {
                self.lock().views = false;
            } else {
                tried = true;
                match link.views(&batches).await {
                    Ok(answer) => {
                        for name in &answer.refused {
                            tracing::warn!(
                                batch = name.as_str(),
                                "the instance refused a clax's view batch as malformed: it is dropped"
                            );
                        }
                        let names: Vec<String> = batches.iter().map(|b| b.name.clone()).collect();
                        keep.views_done(&names).await;
                        // A full call may have left more.
                        self.lock().views = batches.len() >= VIEW_BATCHES_PER_CALL;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "a clax's view batches were not handed over");
                        failed = true;
                    }
                }
            }
        }
        let mut g = self.lock();
        if failed {
            g.failures = g.failures.saturating_add(1);
        } else if tried {
            g.failures = 0;
        }
    }
}

/// The document changes and thread events of one artifact a clax's
/// server publishes on its own bus, heard from when it is made (see the
/// module docs).
pub struct DocsHeard {
    aid: String,
    rx: Mutex<tokio::sync::broadcast::Receiver<clax_core::events::Stamped>>,
}

impl DocsHeard {
    /// Hears `events` from now for artifact `aid`'s document changes and
    /// thread events.
    pub fn new(events: &clax_core::EventBus, aid: &str) -> DocsHeard {
        DocsHeard {
            aid: aid.to_string(),
            rx: Mutex::new(events.subscribe()),
        }
    }

    /// The changes of the artifact's documents and its thread events heard
    /// since the last take, in order; every other event is passed over. A
    /// receiver that fell behind loses what it missed (it is logged).
    pub fn take(&self) -> Vec<Heard> {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(s) => {
                    if let Some(t) = ThreadEvent::of(&s.event, &self.aid) {
                        out.push(Heard::Thread { thread_event: t });
                    } else if let Event::Doc {
                        artifact_id,
                        path,
                        version,
                        private_to,
                        read_level,
                        self_read,
                    } = s.event
                        && artifact_id == self.aid
                    {
                        out.push(Heard::Doc(DocChange {
                            path,
                            version,
                            private_to,
                            read_level,
                            self_read,
                        }));
                    }
                }
                Err(TryRecvError::Lagged(n)) => {
                    tracing::warn!(
                        artifact = self.aid.as_str(),
                        missed = n,
                        "a clax's server fell behind its own events: document changes and thread events are not told"
                    );
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => return out,
            }
        }
    }
}

/// The instance's half of [`DocsChanged`]: publishes each change on `s`'s
/// bus as an event of artifact `aid` (`Event::Doc`, or the thread event's),
/// then makes up the instance's copies of the audit records `aid`'s own
/// store kept ([`crate::app_data_host::AppDataHost::catch_up_audit`]).
/// Acts on `aid` alone (see the module docs' Trust).
///
/// # Errors
/// The app data host's, after every change was published.
pub async fn docs_changed(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    changes: Vec<Heard>,
) -> Result<()> {
    for c in changes {
        let c = match c {
            Heard::Doc(c) => c,
            Heard::Thread { thread_event } => {
                s.events.publish(thread_event.event(aid.as_str()));
                continue;
            }
        };
        s.events.publish(Event::Doc {
            artifact_id: aid.as_str().to_string(),
            path: c.path,
            version: c.version,
            private_to: c.private_to,
            read_level: c.read_level,
            self_read: c.self_read,
        });
    }
    s.app_data.catch_up_audit(aid).await
}

/// A site caller as it crosses to the instance: `kind` `owner`, `person`,
/// `guest`, `link` or `visitor`, and `id` the person's or guest's public
/// ID or the visitor's ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireSiteCaller {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl From<&SiteCaller> for WireSiteCaller {
    fn from(c: &SiteCaller) -> Self {
        let (kind, id) = match c {
            SiteCaller::Holder(Holder::Owner) => ("owner", None),
            SiteCaller::Holder(Holder::Person(p)) => ("person", Some(p.clone())),
            SiteCaller::Holder(Holder::Guest(p)) => ("guest", Some(p.clone())),
            SiteCaller::Holder(Holder::Link) => ("link", None),
            SiteCaller::Visitor(v) => ("visitor", Some(v.clone())),
        };
        WireSiteCaller {
            kind: kind.to_string(),
            id,
        }
    }
}

impl WireSiteCaller {
    /// The caller it names; `None` for a kind it does not know or an ID
    /// missing where one is needed.
    pub fn caller(&self) -> Option<SiteCaller> {
        Some(match (self.kind.as_str(), self.id.clone()) {
            ("owner", None) => SiteCaller::Holder(Holder::Owner),
            ("person", Some(p)) => SiteCaller::Holder(Holder::Person(p)),
            ("guest", Some(p)) => SiteCaller::Holder(Holder::Guest(p)),
            ("link", None) => SiteCaller::Holder(Holder::Link),
            ("visitor", Some(v)) => SiteCaller::Visitor(v),
            _ => return None,
        })
    }
}

/// Whether a site request of `method` for `path` by `caller` is one a
/// clax's server hands the instance (see the module docs): `POST
/// /_clax/api/assets`, `DELETE /_clax/api/assets/<asset ID>`, a holder's
/// `GET` or `HEAD` of `/_clax/api/artifact` (a world visitor's is the
/// clax's own), and `GET` or `HEAD` of a draft's file,
/// `/_clax/draft/<agent>/<token>/…` (its root without the slash is a
/// redirect the clax answers), which the clax serves itself from the
/// drafts the instance sent it and hands over only when it holds none and
/// could not ask for them ([`InstanceLink::drafts`]).
pub fn handed(method: &str, path: &str, caller: &SiteCaller) -> bool {
    match method {
        "POST" => path == "/_clax/api/assets",
        "DELETE" => path
            .strip_prefix("/_clax/api/assets/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/')),
        "GET" | "HEAD" if path == "/_clax/api/artifact" => matches!(caller, SiteCaller::Holder(_)),
        "GET" | "HEAD" => path.strip_prefix("/_clax/draft/").is_some_and(|rest| {
            let mut segs = rest.splitn(3, '/');
            matches!(
                (segs.next(), segs.next(), segs.next()),
                (Some(a), Some(t), Some(_)) if !a.is_empty() && !t.is_empty()
            )
        }),
        _ => false,
    }
}

/// Whether the instance serves a site request of `method` for `path` by
/// `caller` that a clax's server handed over: what [`handed`] names, and a
/// visitor's `GET` or `HEAD` of `/_clax/api/artifact`, which a clax's
/// server on the previous release handed over and this one answers itself.
/// Remove the latter one release after this one, when no object runs the
/// previous release's code.
pub fn served_handed(method: &str, path: &str, caller: &SiteCaller) -> bool {
    handed(method, path, caller)
        || (matches!(method, "GET" | "HEAD")
            && path == "/_clax/api/artifact"
            && matches!(caller, SiteCaller::Visitor(_)))
}

/// A clax's server's way to the instance: it hands over the site requests
/// it cannot answer ([`handed`]), with the caller its site's access check
/// found, and answers with the instance's answer.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait InstanceLink: Send + Sync {
    /// Hands `req`, a site request of artifact `aid`'s site host that
    /// `caller` was let in for, to the instance: its answer.
    async fn hand(
        &self,
        aid: &ArtifactId,
        caller: &SiteCaller,
        req: axum::http::Request<axum::body::Body>,
    ) -> axum::http::Response<axum::body::Body>;

    /// Whether the hosted browser session whose cookie's SHA-256 is
    /// `session` is live and still reads artifact `aid`, as the instance
    /// answers ([`session_reads`]): what an app host's room socket the
    /// instance decided is checked again by on a clax's server, which holds
    /// no hosted session. `false` when the instance did not answer.
    async fn session_reads(&self, session: &str, aid: &str) -> bool;

    /// Asks the instance for its live drafts of artifact `aid`, whole
    /// ([`crate::site_host::push_drafts`]): `true` once it sent them.
    /// `false` (the default) when the ask failed. [`DraftPulls::held`] makes
    /// the asks.
    async fn drafts(&self, _aid: &ArtifactId) -> bool {
        false
    }

    /// Rule 6 for a clax's shell object's server
    /// (`crate::shell_gate`): asks the instance to record a session's first
    /// pass at the clax, which admits the session's holder to the clax's
    /// copies (`crate::access_notices::record_first_pass`): the instance's
    /// answer. Unanswered by a link that does not reach the instance.
    ///
    /// # Errors
    /// The instance's (`NotFound` for a missing clax or person), or the
    /// call's.
    async fn first_pass(
        &self,
        _call: crate::access_notices::FirstPass,
    ) -> clax_core::Result<crate::access_notices::WireRecorded> {
        Err(clax_core::CoreError::NotFound)
    }
}

/// The most draft requests a clax's own server hands the instance in a
/// minute for a draft it does not hold ([`DraftPulls::miss`]).
pub const DRAFT_MISSES_PER_MINUTE: usize = 30;

/// How long after a failed ask for the live drafts a clax's own server
/// asks again ([`DraftPulls::held`]).
pub const DRAFT_PULL_RETRY_SECS: i64 = 5;

/// A clax's own server's draft requests to the instance. A draft's file
/// is served from the drafts the instance sent it: whole once it was sent
/// them ([`DraftPulls::taken`]), else once it asked for them
/// ([`DraftPulls::held`]: one ask in flight, which every request meanwhile
/// awaits; after one failed, none for [`DRAFT_PULL_RETRY_SECS`]). A request
/// for a revision it does not hold (one whose send has not arrived, a
/// token made up) is handed to the instance, which answers it as it holds
/// it (the draft, or 404), at most [`DRAFT_MISSES_PER_MINUTE`] a minute;
/// past that it answers 404 itself, as for a draft that is not.
#[derive(Default)]
pub struct DraftPulls {
    inner: Mutex<PullsInner>,
    turn: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct PullsInner {
    /// Whether the instance sent this server its live drafts whole.
    held: bool,
    /// When the last ask for them failed.
    failed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the recent misses were handed over, the oldest first.
    misses: std::collections::VecDeque<chrono::DateTime<chrono::Utc>>,
}

impl PullsInner {
    /// `Some` when the answer is known at `now` without an ask.
    fn known(&self, now: chrono::DateTime<chrono::Utc>) -> Option<bool> {
        if self.held {
            return Some(true);
        }
        let retry = chrono::Duration::seconds(DRAFT_PULL_RETRY_SECS);
        self.failed_at.filter(|t| now - *t < retry).map(|_| false)
    }
}

impl DraftPulls {
    fn lock(&self) -> std::sync::MutexGuard<'_, PullsInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes that the instance sent this server its live drafts whole.
    pub fn taken(&self) {
        self.lock().held = true;
    }

    /// Whether this server holds the instance's live drafts at `now`,
    /// asking for them by `pull` (`true` once the instance sent them) when
    /// it does not: one ask at a time, whose answer the requests that
    /// waited for it share, and none for [`DRAFT_PULL_RETRY_SECS`] after
    /// one failed.
    pub async fn held<F>(
        &self,
        now: chrono::DateTime<chrono::Utc>,
        pull: impl FnOnce() -> F,
    ) -> bool
    where
        F: std::future::Future<Output = bool>,
    {
        if let Some(known) = self.lock().known(now) {
            return known;
        }
        let _turn = self.turn.lock().await;
        // The ask another request made meanwhile answers this one.
        if let Some(known) = self.lock().known(now) {
            return known;
        }
        let ok = pull().await;
        let mut g = self.lock();
        if ok {
            g.held = true;
        } else {
            g.failed_at = Some(now);
        }
        ok || g.held
    }

    /// Whether a request for a draft this server does not hold may be
    /// handed over at `now`: counted when it may.
    pub fn miss(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let minute = chrono::Duration::seconds(60);
        let mut g = self.lock();
        while g.misses.front().is_some_and(|t| now - *t >= minute) {
            g.misses.pop_front();
        }
        if g.misses.len() >= DRAFT_MISSES_PER_MINUTE {
            return false;
        }
        g.misses.push_back(now);
        true
    }
}

/// What the instance answers [`InstanceLink::session_reads`] from its own
/// store `st`.
///
/// # Errors
/// The store's.
pub fn session_reads(st: &clax_store::Store, session: &str, aid: &str) -> clax_core::Result<bool> {
    match st.browser_session_of_hash(session)? {
        Some(sv) => crate::hosted::session_reads(st, &sv, aid),
        None => Ok(false),
    }
}

/// Request extension: the caller a clax's server decided for a site
/// request it handed over ([`InstanceLink`]). The site's access check
/// takes it in place of the request's cookies, once it finds the caller
/// still reads the artifact (`crate::site_access::site_access_layer`). It
/// is only ever inserted in process: no header makes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandedCaller(pub SiteCaller);

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::db::Level;

    #[test]
    fn only_asset_writes_draft_files_and_a_holders_artifact_read_are_handed() {
        let holder = SiteCaller::Holder(Holder::Link);
        let visitor = SiteCaller::Visitor("v_0123456789abcdef012345".into());
        for (m, p) in [
            ("GET", "/_clax/api/artifact"),
            ("HEAD", "/_clax/api/artifact"),
        ] {
            assert!(handed(m, p, &holder), "{m} {p}");
            assert!(!handed(m, p, &visitor), "a visitor's {m} {p}");
        }
        for (m, p) in [
            ("POST", "/_clax/api/assets"),
            ("DELETE", "/_clax/api/assets/01J0000000000000000000000A"),
            ("GET", "/_clax/draft/a_x/tok/"),
            ("GET", "/_clax/draft/a_x/tok/style.css"),
            ("HEAD", "/_clax/draft/a_x/tok/index.html"),
        ] {
            assert!(handed(m, p, &holder), "{m} {p}");
            assert!(handed(m, p, &visitor), "a visitor's {m} {p}");
        }
        for (m, p) in [
            ("GET", "/_clax/api/assets"),
            ("PUT", "/_clax/api/assets"),
            ("DELETE", "/_clax/api/assets/"),
            ("DELETE", "/_clax/api/assets/a/b"),
            ("PUT", "/_clax/api/docs/notes/1"),
            ("POST", "/_clax/api/analytics"),
            ("GET", "/_clax/api/whoami"),
            ("GET", "/_clax/api/artifact/x"),
            ("POST", "/_clax/api/artifact"),
            ("GET", "/_clax/draft/a_x/tok"),
            ("GET", "/_clax/draft//tok/"),
            ("POST", "/_clax/draft/a_x/tok/"),
            ("GET", "/"),
        ] {
            assert!(!handed(m, p, &holder), "{m} {p}");
        }
    }

    /// Requests that come together make one ask and share its answer; a
    /// failed ask is not made again for a while; once the drafts were sent
    /// whole no ask is made at all.
    #[tokio::test]
    async fn draft_pulls_are_one_at_a_time_shared_and_backed_off() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let p = DraftPulls::default();
        let asks = AtomicUsize::new(0);
        let t0: chrono::DateTime<chrono::Utc> = "2026-12-16T10:00:00Z".parse().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        let rx = std::sync::Mutex::new(Some(rx));
        let ask = || async {
            asks.fetch_add(1, Ordering::SeqCst);
            let rx = rx.lock().unwrap().take();
            match rx {
                Some(rx) => rx.await.unwrap_or(false),
                None => false,
            }
        };
        let answer = async {
            while asks.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            tx.send(false).unwrap();
        };
        let (a, b, c, ()) = tokio::join!(p.held(t0, ask), p.held(t0, ask), p.held(t0, ask), answer);
        assert_eq!((a, b, c), (false, false, false));
        assert_eq!(asks.load(Ordering::SeqCst), 1, "one ask, shared");
        let later = t0 + chrono::Duration::seconds(DRAFT_PULL_RETRY_SECS - 1);
        assert!(!p.held(later, ask).await);
        assert_eq!(asks.load(Ordering::SeqCst), 1, "backed off");
        let again = t0 + chrono::Duration::seconds(DRAFT_PULL_RETRY_SECS);
        assert!(
            p.held(again, || async {
                asks.fetch_add(1, Ordering::SeqCst);
                true
            })
            .await
        );
        assert_eq!(asks.load(Ordering::SeqCst), 2);
        assert!(p.held(again, ask).await);
        assert_eq!(asks.load(Ordering::SeqCst), 2, "held: none asked");
        let sent = DraftPulls::default();
        sent.taken();
        assert!(sent.held(t0, ask).await);
        assert_eq!(asks.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn misses_are_handed_over_a_bounded_number_a_minute() {
        let p = DraftPulls::default();
        let t0: chrono::DateTime<chrono::Utc> = "2026-12-16T10:00:00Z".parse().unwrap();
        for _ in 0..DRAFT_MISSES_PER_MINUTE {
            assert!(p.miss(t0));
        }
        assert!(!p.miss(t0 + chrono::Duration::seconds(59)));
        assert!(p.miss(t0 + chrono::Duration::seconds(60)), "a minute on");
    }

    /// The instance serves what a clax hands over now, and a visitor's
    /// read of the artifact, which the previous release's clax handed.
    #[test]
    fn the_instance_serves_a_visitor_s_artifact_read_the_previous_release_handed() {
        let visitor = SiteCaller::Visitor("v_0123456789abcdef012345".into());
        for m in ["GET", "HEAD"] {
            assert!(!handed(m, "/_clax/api/artifact", &visitor));
            assert!(served_handed(m, "/_clax/api/artifact", &visitor), "{m}");
        }
        assert!(served_handed("POST", "/_clax/api/assets", &visitor));
        assert!(!served_handed("POST", "/_clax/api/artifact", &visitor));
        assert!(!served_handed("GET", "/_clax/api/whoami", &visitor));
    }

    #[test]
    fn a_caller_crosses_as_itself() {
        for c in [
            SiteCaller::Holder(Holder::Owner),
            SiteCaller::Holder(Holder::Person("u_a".into())),
            SiteCaller::Holder(Holder::Guest("u_g".into())),
            SiteCaller::Holder(Holder::Link),
            SiteCaller::Visitor("v1".into()),
        ] {
            let wire: WireSiteCaller =
                serde_json::from_str(&serde_json::to_string(&WireSiteCaller::from(&c)).unwrap())
                    .unwrap();
            assert_eq!(wire.caller(), Some(c));
        }
        for (kind, id) in [("owner", Some("x")), ("person", None), ("admin", None)] {
            let w = WireSiteCaller {
                kind: kind.into(),
                id: id.map(String::from),
            };
            assert_eq!(w.caller(), None, "{kind}");
        }
    }

    #[test]
    fn a_clax_hears_its_own_artifacts_document_changes_alone() {
        let bus = clax_core::EventBus::new();
        let heard = DocsHeard::new(&bus, "abcdefghjkmn");
        let doc = |aid: &str, path: &str| Event::Doc {
            artifact_id: aid.into(),
            path: path.into(),
            version: Some(2),
            private_to: Some("u_x".into()),
            read_level: Level::Interact,
            self_read: None,
        };
        bus.publish(doc("abcdefghjkmn", "notes/1"));
        bus.publish(doc("bcdefghjkmnp", "notes/2"));
        bus.publish(Event::SiteRows {
            artifact_id: "abcdefghjkmn".into(),
        });
        bus.publish(doc("abcdefghjkmn", "notes/3"));
        let got = heard.take();
        let got: Vec<&DocChange> = got.iter().filter_map(Heard::doc).collect();
        assert_eq!(
            got.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
            ["notes/1", "notes/3"]
        );
        assert_eq!(got[0].private_to.as_deref(), Some("u_x"));
        assert_eq!(got[0].read_level, Level::Interact);
        assert!(heard.take().is_empty(), "each once");
    }

    /// A clax's server hears its own artifact's thread events beside its
    /// document changes, in order, and each crosses (as JSON, kept and
    /// sent) to the event it was; a thread that moved to another live page
    /// is that page's event, not told.
    #[test]
    fn a_clax_hears_its_own_artifacts_thread_events_and_they_cross_as_they_were() {
        let bus = clax_core::EventBus::new();
        let aid = "abcdefghjkmn";
        let heard = DocsHeard::new(&bus, aid);
        let events = [
            Event::Thread {
                artifact_id: aid.into(),
                thread: serde_json::json!({"id": "t1", "status": "open"}),
            },
            Event::Comment {
                artifact_id: aid.into(),
                thread_id: "t1".into(),
                comment: serde_json::json!({"id": "c1", "body": "Hi"}),
            },
            Event::ThreadResolved {
                artifact_id: aid.into(),
                thread_id: "t1".into(),
                resolved_by: "viewer:u_x".into(),
                resolved_at: "2026-12-19T00:00:00Z".into(),
            },
            Event::ThreadDeleted {
                artifact_id: aid.into(),
                thread_id: "t1".into(),
                moved: false,
            },
        ];
        bus.publish(Event::Comment {
            artifact_id: "bcdefghjkmnp".into(),
            thread_id: "t2".into(),
            comment: serde_json::json!({}),
        });
        bus.publish(Event::ThreadDeleted {
            artifact_id: aid.into(),
            thread_id: "t3".into(),
            moved: true,
        });
        for e in &events {
            bus.publish(e.clone());
        }
        let got = heard.take();
        assert_eq!(got.len(), events.len(), "{got:?}");
        let wire: Vec<Heard> = serde_json::from_str(&serde_json::to_string(&got).unwrap()).unwrap();
        assert_eq!(wire, got);
        let back: Vec<Event> = wire
            .into_iter()
            .map(|h| match h {
                Heard::Thread { thread_event } => thread_event.event(aid),
                Heard::Doc(d) => panic!("a document change: {d:?}"),
            })
            .collect();
        assert_eq!(back, events);
        // What a server kept before thread events crossed reads back.
        let old = r#"[{"path":"notes/1","version":1,"private_to":null,"read_level":"interact","self_read":null}]"#;
        let kept: Vec<Heard> = serde_json::from_str(old).unwrap();
        assert_eq!(kept[0].doc().map(|d| d.path.as_str()), Some("notes/1"));
    }

    /// A call the fake instance received: what it carried, and whether it
    /// was answered with success.
    #[derive(Clone, Debug, PartialEq)]
    enum Call {
        Docs(Vec<String>),
        Views(Vec<String>),
    }

    /// The instance, held open until the test answers each call in turn.
    #[derive(Default)]
    struct Held {
        calls: Mutex<Vec<Call>>,
        answers: Mutex<std::collections::VecDeque<tokio::sync::oneshot::Sender<bool>>>,
    }

    impl Held {
        async fn answer_of(&self, call: Call) -> bool {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.calls.lock().unwrap().push(call);
            self.answers.lock().unwrap().push_back(tx);
            rx.await.unwrap_or(false)
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        /// Waits, by yielding, until `n` calls were made, then answers the
        /// oldest unanswered one `ok`.
        async fn answer(&self, n: usize, ok: bool) {
            for _ in 0..10_000 {
                if self.calls.lock().unwrap().len() >= n {
                    let tx = self.answers.lock().unwrap().pop_front().expect("a call");
                    let _ = tx.send(ok);
                    return;
                }
                tokio::task::yield_now().await;
            }
            panic!("call {n} never came: {:?}", self.calls());
        }
    }

    impl OutboxLink for Held {
        async fn docs(&self, changes: &[Heard]) -> std::result::Result<(), String> {
            let paths = changes.iter().map(path_of).collect();
            match self.answer_of(Call::Docs(paths)).await {
                true => Ok(()),
                false => Err("refused".into()),
            }
        }

        async fn views(
            &self,
            batches: &[crate::analytics::ViewBatch],
        ) -> std::result::Result<ViewsTaken, String> {
            let names = batches.iter().map(|b| b.name.clone()).collect();
            match self.answer_of(Call::Views(names)).await {
                true => Ok(ViewsTaken {
                    taken: batches.len(),
                    refused: batches
                        .iter()
                        .filter(|b| b.name.starts_with("bad"))
                        .map(|b| b.name.clone())
                        .collect(),
                }),
                false => Err("refused".into()),
            }
        }
    }

    /// The object's storage.
    #[derive(Default)]
    struct Kept {
        docs: Mutex<Vec<Heard>>,
        views: Mutex<Vec<crate::analytics::ViewBatch>>,
    }

    impl OutboxKeep for Kept {
        fn load_docs(&self) -> Vec<Heard> {
            self.docs.lock().unwrap().clone()
        }
        fn keep_docs(&self, docs: &[Heard]) {
            *self.docs.lock().unwrap() = docs.to_vec();
        }
        async fn views_out(&self, limit: usize) -> Vec<crate::analytics::ViewBatch> {
            self.views
                .lock()
                .unwrap()
                .iter()
                .take(limit)
                .cloned()
                .collect()
        }
        async fn views_done(&self, names: &[String]) {
            self.views
                .lock()
                .unwrap()
                .retain(|b| !names.contains(&b.name));
        }
    }

    fn change(path: &str) -> Heard {
        Heard::Doc(DocChange {
            path: path.into(),
            version: Some(1),
            private_to: None,
            read_level: Level::Interact,
            self_read: None,
        })
    }

    /// A document change's path, or a thread event's thread.
    fn path_of(h: &Heard) -> String {
        match h {
            Heard::Doc(d) => d.path.clone(),
            Heard::Thread {
                thread_event: ThreadEvent::Comment { thread_id, .. },
            } => format!("thread:{thread_id}"),
            Heard::Thread { .. } => "thread".into(),
        }
    }

    fn batch(name: &str) -> crate::analytics::ViewBatch {
        crate::analytics::ViewBatch {
            name: name.into(),
            days: Vec::new(),
        }
    }

    fn docs(paths: &[&str]) -> Call {
        Call::Docs(paths.iter().map(|p| p.to_string()).collect())
    }

    fn views(names: &[&str]) -> Call {
        Call::Views(names.iter().map(|p| p.to_string()).collect())
    }

    /// What waits in storage and in memory agree, and is `paths`.
    fn agree(outbox: &Outbox, kept: &Kept, paths: &[&str]) {
        let stored: Vec<String> = kept.load_docs().iter().map(path_of).collect();
        assert_eq!(stored, paths, "storage");
        let memory: Vec<String> = outbox
            .lock()
            .docs
            .iter()
            .flatten()
            .map(|(_, c)| path_of(c))
            .collect();
        assert_eq!(memory, paths, "memory");
        assert_eq!(
            outbox.waiting(),
            !paths.is_empty() || !kept.views.lock().unwrap().is_empty()
        );
    }

    /// An alarm's send and a request's send that overlap, in each order and
    /// with the first failing or not: nothing is lost, nothing is sent
    /// twice, and storage and memory agree afterwards.
    #[tokio::test]
    async fn overlapping_sends_lose_nothing_and_send_nothing_twice() {
        for (alarm_first, first_ok) in [(true, true), (true, false), (false, true), (false, false)]
        {
            let case = format!("alarm first {alarm_first}, first ok {first_ok}");
            let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
            kept.views.lock().unwrap().extend(vec![batch("v1")]);
            outbox.views_added();
            let alarm = outbox.tell(&link, &kept, vec![change("a")], true);
            let request = outbox.tell(&link, &kept, vec![change("b")], false);
            let drive = async {
                if alarm_first {
                    // The alarm sends "a" and is held; the request adds "b"
                    // meanwhile and waits its turn.
                    link.answer(1, first_ok).await;
                    link.answer(2, true).await; // the alarm's views
                    link.answer(3, true).await; // the request's documents
                } else {
                    link.answer(1, first_ok).await; // the request's "b"
                    link.answer(2, true).await; // the alarm's documents
                    link.answer(3, true).await; // the alarm's views
                }
            };
            if alarm_first {
                tokio::join!(alarm, request, drive);
            } else {
                tokio::join!(request, alarm, drive);
            }
            let calls = link.calls();
            let want = match (alarm_first, first_ok) {
                (true, true) => vec![docs(&["a"]), views(&["v1"]), docs(&["b"])],
                (true, false) => vec![docs(&["a"]), views(&["v1"]), docs(&["a", "b"])],
                (false, true) => vec![docs(&["b"]), docs(&["a"]), views(&["v1"])],
                (false, false) => vec![docs(&["b"]), docs(&["b", "a"]), views(&["v1"])],
            };
            assert_eq!(calls, want, "{case}");
            agree(&outbox, &kept, &[]);
            assert!(!outbox.waiting(), "{case}");
        }
    }

    /// A change added while a send is in flight rides the next send, and
    /// what the failed one carried stays, in storage as in memory.
    #[tokio::test]
    async fn a_failed_send_keeps_what_it_carried_and_what_came_meanwhile() {
        let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
        let send = outbox.tell(&link, &kept, vec![change("a")], false);
        let drive = async {
            link.answer(1, false).await;
        };
        tokio::join!(send, drive, async {
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
        });
        agree(&outbox, &kept, &["a"]);
        outbox.add_docs(&kept, vec![change("b")]);
        agree(&outbox, &kept, &["a", "b"]);
        // A later object life reads them back from storage.
        let woken = Outbox::default();
        let send = woken.tell(&link, &kept, Vec::new(), false);
        tokio::join!(send, link.answer(2, true));
        assert_eq!(link.calls()[1], docs(&["a", "b"]));
        agree(&woken, &kept, &[]);
    }

    /// At most [`VIEW_BATCHES_PER_CALL`] batches a call, the oldest first;
    /// one the instance refused is dropped and holds back none of the
    /// others; while more wait, the outbox says so.
    #[tokio::test]
    async fn view_batches_go_a_bounded_call_at_a_time_and_a_refused_one_is_dropped() {
        let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
        let mut all: Vec<crate::analytics::ViewBatch> = vec![batch("bad-1")];
        all.extend((0..VIEW_BATCHES_PER_CALL + 2).map(|i| batch(&format!("v{i:02}"))));
        kept.views.lock().unwrap().extend(all);
        outbox.views_added();
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), true),
            link.answer(1, true)
        );
        let Call::Views(first) = &link.calls()[0] else {
            panic!("views");
        };
        assert_eq!(first.len(), VIEW_BATCHES_PER_CALL);
        assert_eq!(first[0], "bad-1", "the oldest first");
        assert!(outbox.waiting(), "more wait");
        let left: Vec<String> = kept
            .views
            .lock()
            .unwrap()
            .iter()
            .map(|b| b.name.clone())
            .collect();
        assert_eq!(
            left,
            ["v15", "v16", "v17"],
            "the refused one is dropped with the taken"
        );
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), true),
            link.answer(2, true)
        );
        assert_eq!(link.calls()[1], views(&["v15", "v16", "v17"]));
        assert!(kept.views.lock().unwrap().is_empty());
        tokio::join!(outbox.tell(&link, &kept, Vec::new(), true));
        assert!(!outbox.waiting(), "a call that finds none left clears it");
        assert_eq!(link.calls().len(), 2, "no empty call");
    }

    /// A send under way on a task of its own wants no alarm for the
    /// changes it carries; once it went through none is wanted, and once
    /// it failed the alarm is, as it is for view batches.
    #[tokio::test]
    async fn a_send_under_way_wants_no_alarm_and_a_failed_one_does() {
        let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
        outbox.add_docs(&kept, vec![change("a")]);
        assert!(outbox.due(), "kept, and no send under way");
        outbox.sending();
        assert!(!outbox.due(), "its send is under way");
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), false),
            link.answer(1, true)
        );
        outbox.sent();
        assert!(!outbox.waiting() && !outbox.due(), "delivered: no alarm");
        outbox.add_docs(&kept, vec![change("b")]);
        outbox.sending();
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), false),
            link.answer(2, false)
        );
        outbox.sent();
        assert!(outbox.due(), "a failed send wants the alarm");
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), false),
            link.answer(3, true)
        );
        assert!(!outbox.due());
        outbox.views_added();
        assert!(outbox.due(), "view batches go from the alarm");
    }

    /// Each failure in a row waits twice as long, up to the cap; a send
    /// that goes through ends the wait.
    #[tokio::test]
    async fn failed_sends_back_off_and_a_success_resets() {
        let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
        kept.views.lock().unwrap().extend(vec![batch("v1")]);
        outbox.views_added();
        assert_eq!(outbox.retry_in(), None);
        let mut waits = Vec::new();
        for n in 1..=10 {
            tokio::join!(
                outbox.tell(&link, &kept, Vec::new(), true),
                link.answer(n, false)
            );
            waits.push(outbox.retry_in().unwrap().as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 320, 600, 600, 600]);
        assert!(outbox.waiting(), "nothing was lost");
        tokio::join!(
            outbox.tell(&link, &kept, Vec::new(), true),
            link.answer(11, true)
        );
        assert_eq!(outbox.retry_in(), None);
        assert!(!outbox.waiting());
    }

    /// Past [`DOCS_KEPT`] the oldest document changes are dropped; one
    /// added while a send is in flight is never dropped by that send's
    /// answer.
    #[tokio::test]
    async fn the_document_changes_kept_are_capped_oldest_first() {
        let (link, kept, outbox) = (Held::default(), Kept::default(), Outbox::default());
        let many: Vec<Heard> = (0..DOCS_KEPT + 3)
            .map(|i| change(&format!("d{i}")))
            .collect();
        outbox.add_docs(&kept, many);
        let stored = kept.load_docs();
        assert_eq!(stored.len(), DOCS_KEPT);
        assert_eq!(path_of(&stored[0]), "d3");
        let send = outbox.tell(&link, &kept, Vec::new(), false);
        let more = async {
            link.answer(1, true).await;
        };
        // While the send is held, more changes come and push past the cap.
        let add = async {
            for _ in 0..10_000 {
                if !link.calls().is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
            outbox.add_docs(&kept, vec![change("late-1"), change("late-2")]);
        };
        tokio::join!(send, add, more);
        agree(&outbox, &kept, &["late-1", "late-2"]);
    }
}
