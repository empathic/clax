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
//!   whole. The host calls [`SiteSync::flush_since`] after each request and
//!   before its answer leaves, so the next site request after a
//!   revocation's answer is refused, even when another flush took the
//!   revocation off the due list first ([`SiteSync::catch_up`]). The artifacts made before the sync ran are sent by
//!   [`SiteSync::pass`], a bounded batch at a time from the host's alarm,
//!   resumed after the last artifact sent ([`clax_store::Store::clax_sync_state`]);
//!   the store records when a pass first sent every artifact.
//! - [`pull`], when an artifact's own server that holds no copy asks for
//!   one: its copy is sent as [`SiteSync`] sends any, and the answer
//!   ([`Pulled`]) says whether the instance holds the artifact and whether
//!   a pass has sent every artifact its copy.
//! - [`push_drafts`], whenever an artifact's live drafts change (a revision,
//!   an end, an idle sweep: `Event::Drafts`, heard by [`SiteSync`]): what
//!   changed since the last send that server took (each revised agent's
//!   draft, each ended agent's end), or, when its own server asks for them
//!   or the instance has sent it nothing since it started, the whole set
//!   ([`DraftsCopy`]), which that server keeps in memory alone, so it
//!   serves `/_clax/draft/…` itself and an ended draft is gone there too.
//! - [`admit_room`], as the instance decides an app host room socket of a
//!   hosted browser session that an artifact's own server holds: the
//!   session's holder is admitted and its rows sent. That socket stays the
//!   instance's; a socket on the clax's own site lives by its pass.
//!
//! Copies of one artifact are read and sent one at a time ([`Sends`]), so
//! a copy read later never arrives before one read earlier.
//!
//! The same sync relays the instance's events about each clax to the
//! clax's shell object, whose hub carries the clax's stream topics
//! ([`SiteHost::relay`], [`clax_realtime::relay`]): each event a clax's
//! topic carries (but a presence change, the clax's own) is numbered in
//! its clax's sequence as the sync hears it, queued, and sent by the
//! flush, after the copies (so a client refetching on a version reads it
//! there), in batches that keep the order the instance published them in.
//! A clax whose copy is still due (failed, held by another flush, or due
//! again) keeps its events queued until a flush delivered the copy, so its
//! tabs never refetch from rows the event is not in. A batch that fails
//! stays queued, first, for the next flush; past [`RELAY_QUEUE`] queued
//! events of one clax the oldest are dropped, and the clax's server,
//! finding the gap, tells its streams to refetch ([`relay_in`]). Each
//! clax's epoch and next sequence are kept ([`RelayMarks`]) as soon as its
//! events are numbered, before any is sent, so a server built anew over
//! the same storage (a wake) goes on with that numbering: only events
//! really lost (queued and never sent) make a gap. A receiver that fell
//! behind starts a new epoch for every clax, which the next batch of each
//! reports as a gap. A deleted artifact's queued events (its deletion
//! among them) are sent before its server is erased, and its numbering is
//! then forgotten.
//!
//! # Who may wait on whom
//!
//! The instance and the claxen's servers call each other, so these rules
//! keep any wait off a cycle:
//!
//! 1. The instance waits on an artifact's own server only in a send (a
//!    copy, [`SiteHost::send`], or an erase, [`SiteHost::erase`]), only
//!    while it holds that artifact's send ([`Sends::hold`]), and at most
//!    [`SEND_TIMEOUT`]; and, where the server keeps the artifact's
//!    documents (the Worker's), in a document call
//!    ([`crate::app_data_host::AppDataHost`]), which that server answers
//!    calling nothing that waits on the instance (only the documents' old
//!    object, during their move, which calls nothing).
//! 2. An artifact's own server answers a copy or an erase without calling
//!    the instance: what the copy changed is checked again on its sockets
//!    after it answered (the Worker's object, `clax_worker`'s `clax`
//!    module). So a send waits on nothing that waits on the instance, and
//!    a wait for a send's hold (at most [`HOLD_TIMEOUT`]) always ends.
//! 3. A call from artifact X's own server waits, before it is answered,
//!    for X's send alone, and only where its caller needs X's copy sent:
//!    a pull ([`pull`]), a room admission ([`admit_room`]), a first
//!    pass's admission of its holder
//!    (`crate::access_notices::record_first_pass`, [`admit_pass`]) and a
//!    handed site request that changed X ([`SiteSync::flush_one`]), each
//!    bounded.
//!    By rule 2 the send it waits for waits on nothing that waits on it.
//!    Whatever else is due goes after the answer, in a flush that never
//!    waits for a send's hold ([`SiteSync::flush_for_clax`]), so a server
//!    that calls the instance while it takes a copy in all the same (one
//!    built before rule 2) waits on no send either. What that flush finds
//!    held is left due ([`Sends::again`]) for the send that holds it.
//! 4. A request's own flush ([`SiteSync::flush`]) waits for a held
//!    artifact's send, bounded, and goes on while a round sent something
//!    (at most [`FLUSH_ROUNDS`]): what became due while its own copies
//!    were in flight is sent before it answers, or stays due with the
//!    alarm set. A send that does not flush after it (a pull, a room
//!    admission, a pass admitted) leaves what became due meanwhile to
//!    the next flush or the alarm.
//!
//!    The due list is one for all flushes, so a change a request made may
//!    have been taken by another flush still sending it. Last, then, the
//!    request's own flush ([`SiteSync::flush_since`]) catches up
//!    ([`SiteSync::catch_up`]): for each artifact that what changed while
//!    the request was handled names and another flush held taken when it
//!    began, it waits for that artifact's send, bounded, and sends a copy
//!    read after it began unless one was taken in meanwhile. A request
//!    that changed nothing waits on no other send, nor does a flush of no
//!    request (the alarm's, a socket message's, a push's). Only a
//!    request's flush on the instance takes this wait, never
//!    [`SiteSync::flush_for_clax`] nor [`SiteSync::flush_one`]; it holds
//!    no artifact while it waits, and the send it waits for waits on
//!    nothing that waits on it (rule 2), so it closes no cycle. Each
//!    artifact is caught up once, so a stream of changes cannot keep it
//!    going. A request's answer waits so at most [`HOLD_TIMEOUT`] and
//!    [`SEND_TIMEOUT`] (twice that where its app data has to move) for
//!    each artifact changed while it was handled that another flush holds.
//! 5. Every wait is bounded, and what does not end in time is left due:
//!    the alarm comes back for it ([`SiteSync::behind`]). A send that
//!    timed out may still arrive: each copy carries a sequence
//!    ([`SiteCopy::seq`]) and a server takes in none older than the last
//!    it took, while a copy that failed leaves its artifact's whole copy
//!    due, which overtakes it. A server refusing the copy just sent shows
//!    the sequence fell behind it: the sequence moves past what it holds
//!    ([`Sends::overtake`]).
//!
//! The relays keep the same rules: the instance waits on a clax's server
//! in a relay only while it holds that clax's relay send (a hold of their
//! own, apart from the copies', so a relay never waits for a copy nor a
//! copy for a relay), at most [`HOLD_TIMEOUT`] for the hold and
//! [`SEND_TIMEOUT`] for the call; a clax's server takes a relay in
//! without calling the instance ([`relay_in`]); and a flush after a call
//! from a clax's server never waits for a relay's hold: a clax whose
//! relay another flush is sending keeps its events queued, for the next
//! flush or the alarm ([`SiteSync::behind`]).
//!
//! What a flush took off the due list is owed until it is sent: dropped
//! (its request cancelled), failed or timed out, it stays due. A deleted
//! artifact's erase is owed in the store too (`clax_erase_owed`, made in
//! the deletion's own transaction for an artifact whose server was sent a
//! copy), so it outlives the instance's restart, and [`SiteSync::pass`],
//! from the alarm, erases what is still owed.
//!
//! The clax's half is [`take_in`]: it imports a [`SiteCopy`] and brings
//! what its server holds in memory in step (the live page set, a page a
//! join merged away included,
//! `clax_store::Store::live_origin`; the hidden set and the visibility
//! generation move with the import itself), then tells its own room
//! sockets to check again.

use clax_core::events::AccessOf;
use clax_core::{ArtifactId, CoreError, Event, Result};
use clax_realtime::relay::{RelayBatch, RelayOrder, Relayed};
use clax_store::clax_admissions::Admission;
use clax_store::clax_rows::ClaxRows;
use clax_store::site_sessions::Holder;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The longest the instance waits for an artifact's own server to answer a
/// copy or an erase: then the call has failed, and the artifact stays due.
/// A copy is taken in within milliseconds, a cold server within a second
/// or two; a request waiting behind a send that will never end answers
/// well within a client's own patience.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest a send waits for another send of the same artifact to let
/// go ([`Sends::hold`]): two sends' bound, so one whole send ends first.
pub const HOLD_TIMEOUT: Duration = Duration::from_secs(20);

/// The most rounds one flush sends ([`SiteSync::flush`]): each takes what
/// became due during the one before, so what a send held back is sent
/// before the flush ends. What is due after the last stays due.
pub const FLUSH_ROUNDS: usize = 4;

/// The most events a [`SiteSync`] remembers what each made due, newest
/// kept ([`SiteSync::flush_since`]).
pub const HEARD_LOG: usize = 1024;

/// One call to an artifact's own server: the rows it takes in, in order
/// ([`clax_store::Store::import_clax`]), and the artifact's own visitor
/// keys ([`crate::site_access::VisitorKeys::of_clax`]), so a visitor secret
/// it mints is taken at its site alone. It never carries the owner's token
/// nor the instance's keys: the server acts as the owner, for an owner's
/// pass, with a secret of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteCopy {
    pub artifact: String,
    pub keys: crate::site_access::VisitorKeys,
    pub rows: Vec<ClaxRows>,
    /// Where the copy stands among those sent to its server
    /// ([`Sends::mint`]): minted while its artifact is held, in the read
    /// of its rows, so a copy read later has a greater one, across the
    /// instance's restarts too. The server takes in only a copy greater
    /// than the last it took ([`take_in`]): one that arrives late (its
    /// send timed out and a newer one was taken since) is answered as
    /// taken and changes nothing. 0 is a copy of no sequence, always taken.
    #[serde(default)]
    pub seq: u64,
}

/// An artifact's live drafts as its own server takes them
/// ([`push_drafts`]): `whole`, every one (an empty list ends every one it
/// held); else the drafts of the agents whose draft changed, each in place
/// of the one it held of that agent, and the agents whose draft `ended`.
/// It crosses as [`DraftsCopy::encode`] makes it: the files' bytes as they
/// are, never base64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftsCopy {
    pub artifact: String,
    pub whole: bool,
    pub drafts: Vec<clax_core::drafts::DraftCopy>,
    pub ended: Vec<String>,
}

/// [`DraftsCopy`]'s header on the wire.
#[derive(Serialize, Deserialize)]
struct WireDrafts {
    artifact: String,
    whole: bool,
    drafts: Vec<WireDraft>,
    ended: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct WireDraft {
    agent: String,
    harness: String,
    base_version: u32,
    note: Option<String>,
    token: String,
    updated_at: chrono::DateTime<chrono::Utc>,
    files: Option<BTreeMap<String, WireFile>>,
    withheld: BTreeSet<String>,
}

/// A draft file on the wire: removed, or its type and how many of the
/// bytes after the header are its own.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WireFile {
    Removed,
    Bytes { content_type: String, len: usize },
}

impl DraftsCopy {
    /// The copy as it crosses: the header's length (4 bytes, big-endian),
    /// the header as JSON (every field but the files' bytes), then every
    /// file's bytes in the header's order.
    pub fn encode(&self) -> Vec<u8> {
        use clax_core::drafts::DraftFile;
        let mut bytes: Vec<u8> = Vec::new();
        let drafts = self
            .drafts
            .iter()
            .map(|d| WireDraft {
                agent: d.agent.clone(),
                harness: d.harness.clone(),
                base_version: d.base_version,
                note: d.note.clone(),
                token: d.token.clone(),
                updated_at: d.updated_at,
                files: d.files.as_ref().map(|files| {
                    files
                        .iter()
                        .map(|(p, f)| {
                            let w = match f {
                                DraftFile::Removed => WireFile::Removed,
                                DraftFile::Bytes {
                                    bytes: b,
                                    content_type,
                                } => {
                                    bytes.extend_from_slice(b);
                                    WireFile::Bytes {
                                        content_type: content_type.clone(),
                                        len: b.len(),
                                    }
                                }
                            };
                            (p.clone(), w)
                        })
                        .collect()
                }),
                withheld: d.withheld.clone(),
            })
            .collect();
        let header = serde_json::to_vec(&WireDrafts {
            artifact: self.artifact.clone(),
            whole: self.whole,
            drafts,
            ended: self.ended.clone(),
        })
        .unwrap_or_default();
        let mut out = Vec::with_capacity(4 + header.len() + bytes.len());
        out.extend_from_slice(&(header.len() as u32).to_be_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(&bytes);
        out
    }

    /// The copy [`DraftsCopy::encode`] made `b` of.
    ///
    /// # Errors
    /// [`CoreError::Invalid`] for anything else.
    pub fn decode(b: &[u8]) -> Result<DraftsCopy> {
        use clax_core::drafts::DraftFile;
        let bad = |why: &str| CoreError::Invalid {
            code: "not_drafts_copy",
            message: format!("not a drafts copy: {why}"),
        };
        let (len, rest) = b.split_first_chunk::<4>().ok_or_else(|| bad("too short"))?;
        let len = u32::from_be_bytes(*len) as usize;
        if rest.len() < len {
            return Err(bad("its header is cut short"));
        }
        let (header, mut bytes) = rest.split_at(len);
        let w: WireDrafts = serde_json::from_slice(header).map_err(|e| bad(&e.to_string()))?;
        let mut drafts = Vec::with_capacity(w.drafts.len());
        for d in w.drafts {
            let files = match d.files {
                None => None,
                Some(files) => {
                    let mut out = BTreeMap::new();
                    for (p, f) in files {
                        let f = match f {
                            WireFile::Removed => DraftFile::Removed,
                            WireFile::Bytes { content_type, len } => {
                                if bytes.len() < len {
                                    return Err(bad("its files are cut short"));
                                }
                                let (mine, after) = bytes.split_at(len);
                                bytes = after;
                                DraftFile::Bytes {
                                    bytes: mine.into(),
                                    content_type,
                                }
                            }
                        };
                        out.insert(p, f);
                    }
                    Some(out)
                }
            };
            drafts.push(clax_core::drafts::DraftCopy {
                agent: d.agent,
                harness: d.harness,
                base_version: d.base_version,
                note: d.note,
                token: d.token,
                updated_at: d.updated_at,
                files,
                withheld: d.withheld,
            });
        }
        if !bytes.is_empty() {
            return Err(bad("bytes no file names"));
        }
        Ok(DraftsCopy {
            artifact: w.artifact,
            whole: w.whole,
            drafts,
            ended: w.ended,
        })
    }

    /// Takes the copy into `drafts`, the registry of artifact
    /// [`DraftsCopy::artifact`]'s own server.
    pub fn hold_in(self, drafts: &clax_core::drafts::Drafts) {
        if self.whole {
            drafts.hold_copies(&self.artifact, self.drafts);
            return;
        }
        for agent in &self.ended {
            drafts.end_copy(&self.artifact, agent);
        }
        for d in self.drafts {
            drafts.hold_copy(&self.artifact, d);
        }
    }
}

/// Where artifacts' sites are served (see the module docs).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait SiteHost: Send + Sync {
    /// Whether this server's own store serves every artifact's site: then
    /// nothing is handed off, and the other calls are never made.
    fn served_here(&self) -> bool;

    /// Hands `copy` to artifact `aid`'s own server: `Ok(None)` once it took
    /// it in; `Ok(Some(taken))` when it holds a copy numbered `taken`, not
    /// below `copy`'s ([`SiteCopy::seq`]), and took nothing.
    async fn send(&self, aid: &ArtifactId, copy: SiteCopy) -> Result<Option<u64>>;

    /// Erases everything artifact `aid`'s own server keeps (it was
    /// deleted).
    async fn erase(&self, aid: &ArtifactId) -> Result<()>;

    /// Hands `drafts`, artifact `aid`'s live drafts or what changed of
    /// them, to its own server, which has taken them when this returns
    /// `Ok` ([`push_drafts`]). Nothing by default.
    async fn send_drafts(&self, _aid: &ArtifactId, _drafts: DraftsCopy) -> Result<()> {
        Ok(())
    }

    /// Hands `batch`, events of artifact `aid` its stream topics carry, to
    /// the clax's server that carries them (its shell object), which has
    /// taken it in ([`relay_in`]) when this returns `Ok`. A server that was
    /// erased takes nothing in, and that is `Ok` too: nothing is left to
    /// tell it. The default (a host that carries every topic itself) takes
    /// nothing.
    ///
    /// # Errors
    /// When that server did not take it in: the batch stays queued, first,
    /// for the next flush.
    async fn relay(&self, _aid: &ArtifactId, _batch: RelayBatch) -> Result<()> {
        Ok(())
    }

    /// Whether `claim` may write on artifact `aid` now, as the server that
    /// holds the artifact's live seats answers (its shell object, which
    /// counts the write as input on that seat): `Ok(None)` where this
    /// server's own seats decide (the default), as they do where that
    /// server holds no copy of the artifact, and so no seat of it.
    ///
    /// # Errors
    /// When that server did not answer: the write is then refused
    /// (`crate::seats::require_seat`), never let through on seats that are
    /// not the artifact's.
    async fn may_write(
        &self,
        _aid: &ArtifactId,
        _claim: &clax_core::seats::Claim,
    ) -> Result<Option<bool>> {
        Ok(None)
    }

    /// Artifact `aid`'s live view as the server that holds its live seats
    /// and presence has it (its shell object): its presence and seat
    /// counts, `spectator` (a seat key) first noted as viewing there when
    /// it holds no seat ([`live_view_here`]). `None` where this server's
    /// own seats and presence are the artifact's (the default), or that
    /// server did not answer.
    async fn live_view(&self, _aid: &ArtifactId, _spectator: Option<String>) -> Option<LiveView> {
        None
    }
}

/// An artifact's live view ([`SiteHost::live_view`]): what the spectator
/// snapshot and the presence route show of its presence and seats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveView {
    pub presence: Vec<clax_core::presence::PresenceView>,
    pub counts: clax_realtime::seats::Counts,
}

/// [`SiteHost::live_view`]'s answer on the server that holds `aid`'s live
/// seats and presence: `spectator` noted as viewing unless seated, then
/// the view.
pub fn live_view_here(s: &crate::state::AppState, aid: &str, spectator: Option<&str>) -> LiveView {
    if let Some(k) = spectator
        && !s.seats.is_seated(aid, k)
    {
        s.seats.see_spectator(aid, k);
    }
    LiveView {
        presence: s.presence.for_artifact(aid),
        counts: s.seats.counts(aid),
    }
}

/// This server's own store serves every site: nothing is handed off.
pub struct LocalSites;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SiteHost for LocalSites {
    fn served_here(&self) -> bool {
        true
    }

    async fn send(&self, _aid: &ArtifactId, _copy: SiteCopy) -> Result<Option<u64>> {
        Ok(None)
    }

    async fn erase(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }
}

/// Sends artifact `aid`'s own server its live drafts ([`DraftsCopy`]), one
/// at a time with its copies ([`Sends`]): with `whole`, or when nothing was
/// sent it since this server started, every one, the newest with their
/// files while they come to at most
/// [`clax_core::drafts::MAX_HELD_COPY_BYTES`]; else what changed since the
/// last send it took ([`Sends`] keeps each agent's token sent): each agent
/// whose revision is new, with its files, and each whose draft ended;
/// nothing when nothing did. Nothing where this server's own store serves
/// every site.
///
/// It waits for another send of the artifact as a pull does, at most
/// [`HOLD_TIMEOUT`], and for its own at most [`SEND_TIMEOUT`].
///
/// # Errors
/// The site host's, or `Io` (timed out): the drafts are left due
/// ([`SiteSync`] sends them again), and what was sent before stays what
/// the next send is told against.
pub async fn push_drafts(s: &crate::state::AppState, aid: &ArtifactId, whole: bool) -> Result<()> {
    push_drafts_with(s, aid, whole, Wait::Bounded)
        .await
        .map(|_| ())
}

/// [`push_drafts`], waiting for another send of the artifact by `wait`:
/// `Ok(false)` when another send holds it and `wait` is [`Wait::Never`]
/// (the drafts are left due again for that send's request).
async fn push_drafts_with(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    whole: bool,
    wait: Wait,
) -> Result<bool> {
    if s.site_host.served_here() {
        return Ok(true);
    }
    let Some(_one) = s
        .site_sends
        .hold_for(aid.as_str(), wait, Owe::Drafts)
        .await?
    else {
        return Ok(false);
    };
    let sent = s.site_sends.drafts_sent(aid.as_str());
    let (copy, now) = match sent.filter(|_| !whole) {
        None => {
            let drafts = s
                .drafts
                .copies(aid.as_str(), clax_core::drafts::MAX_HELD_COPY_BYTES);
            let now = drafts
                .iter()
                .map(|d| (d.agent.clone(), d.token.clone()))
                .collect();
            let copy = DraftsCopy {
                artifact: aid.as_str().to_string(),
                whole: true,
                drafts,
                ended: Vec::new(),
            };
            (copy, now)
        }
        Some(sent) => {
            let live = s.drafts.live_tokens(aid.as_str());
            let ended: Vec<String> = sent
                .keys()
                .filter(|a| !live.contains_key(*a))
                .cloned()
                .collect();
            let mut now: BTreeMap<String, String> = sent.clone();
            for a in &ended {
                now.remove(a);
            }
            let mut drafts = Vec::new();
            for (agent, token) in &live {
                if sent.get(agent) == Some(token) {
                    continue;
                }
                if let Some(d) = s.drafts.copy_of(aid.as_str(), agent) {
                    now.insert(agent.clone(), d.token.clone());
                    drafts.push(d);
                }
            }
            if drafts.is_empty() && ended.is_empty() {
                return Ok(true);
            }
            let copy = DraftsCopy {
                artifact: aid.as_str().to_string(),
                whole: false,
                drafts,
                ended,
            };
            (copy, now)
        }
    };
    s.site_sends
        .bounded(s.site_host.send_drafts(aid, copy))
        .await?;
    s.site_sends.drafts_were_sent(aid.as_str(), now);
    Ok(true)
}

/// Admits the holder of the hosted browser session whose cookie's SHA-256
/// is `session` to artifact `aid`'s own site
/// ([`clax_store::Store::clax_admit`]) as the instance decides an app host
/// room socket of `aid` for that session, which `aid`'s own server holds,
/// and sends that server the holder's rows, one at a time with the
/// artifact's other copies ([`Sends`]): a later sign-out, change of the
/// person's rights or revocation then reaches that server ([`SiteSync`]),
/// and its room recheck closes the socket. The
/// session is read again with the admission, so one that stopped reading
/// `aid` before it is refused rather than missed. Nothing is done where
/// this server's own store serves every site.
///
/// # Errors
/// `NotFound` when the session has ended or no longer reads `aid`, or
/// `aid` was deleted: the socket is refused; the store's and the site
/// host's.
pub async fn admit_room(s: &crate::state::AppState, aid: &ArtifactId, session: &str) -> Result<()> {
    if s.site_host.served_here() {
        return Ok(());
    }
    let _one = s.site_sends.hold(aid.as_str()).await?;
    let (id, hash) = (aid.clone(), session.to_string());
    let sends = s.site_sends.clone();
    let (rows, seq) = s
        .store
        .call(move |st| {
            let holder = admit_in(st, &id, &hash)?;
            Ok((st.export_holder(&holder, Some(&hash))?, sends.mint(st)?))
        })
        .await?;
    let copy = SiteCopy {
        artifact: aid.as_str().to_string(),
        keys: s.clax_visitor_keys(aid),
        rows: vec![rows],
        seq,
    };
    let sent = send_copy(s, aid, copy).await;
    if sent.is_err() {
        // A copy that may yet arrive late is overtaken by a whole one.
        s.site_sends.again(aid.as_str());
    }
    sent
}

/// [`admit_room`] as the instance records session `session`'s first pass
/// at `aid` (rule 6), before the pass is issued: the holder admitted, and
/// a whole copy of the artifact with their rows sent ([`resend`]), as the
/// artifact's server may hold none yet.
///
/// # Errors
/// As [`admit_room`]'s.
pub async fn admit_pass(s: &crate::state::AppState, aid: &ArtifactId, session: &str) -> Result<()> {
    if s.site_host.served_here() {
        return Ok(());
    }
    let (id, hash) = (aid.clone(), session.to_string());
    let admission = s
        .store
        .call(move |st| {
            let holder = admit_in(st, &id, &hash)?;
            Ok(Admission {
                artifact_id: id.as_str().to_string(),
                holder,
                browser_session: Some(hash),
                admitted_at: String::new(),
            })
        })
        .await?;
    resend(s, aid.as_str(), vec![admission]).await
}

/// Admits the holder of the hosted browser session whose cookie's SHA-256
/// is `hash` to `aid`'s own site, while the session reads it.
fn admit_in(st: &clax_store::Store, aid: &ArtifactId, hash: &str) -> Result<Holder> {
    if st.clax_deleted(aid)? {
        return Err(CoreError::NotFound);
    }
    let sv = st
        .browser_session_of_hash(hash)?
        .ok_or(CoreError::NotFound)?;
    if !crate::hosted::session_reads(st, &sv, aid.as_str())? {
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
    st.clax_admit(aid, &holder, Some(hash))?;
    Ok(holder)
}

/// Sends `copy` to artifact `aid`'s own server, bounded ([`SEND_TIMEOUT`]).
/// A server that holds a copy numbered past it took nothing: the copies'
/// sequence fell behind that server's (the instance's store restored or
/// replaced while the servers kept theirs; a copy merely arriving late is
/// never this send's), so the sequence moves past it ([`Sends::overtake`])
/// and the send fails, its artifact left due for a copy numbered after.
///
/// # Errors
/// The site host's, a send that timed out, and `Io` for a copy refused as
/// numbered behind.
async fn send_copy(s: &crate::state::AppState, aid: &ArtifactId, copy: SiteCopy) -> Result<()> {
    let Some(taken) = s.site_sends.bounded(s.site_host.send(aid, copy)).await? else {
        return Ok(());
    };
    s.site_sends.again(aid.as_str());
    let sends = s.site_sends.clone();
    s.store.call(move |st| sends.overtake(st, taken)).await?;
    Err(CoreError::Io(std::io::Error::other(format!(
        "the own server of {aid} holds a copy numbered {taken}, past the copy sent: the sequence moved past it"
    ))))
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
            // Bounded as a send is ([`SEND_TIMEOUT`]): one that ends late
            // has moved it, and a later copy finds it moved.
            if let Err(e) = s
                .site_sends
                .bounded(
                    s.app_data
                        .call(aid, clax_store::app_data::AppDataOp::FoldMark),
                )
                .await
            {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's app data did not move before its copy");
                s.site_sends.unmoved(aid.as_str());
                return false;
            }
            true
        }
        Ok(false) => true,
        Err(e) => {
            tracing::warn!(artifact = aid.as_str(), error = %e, "whether an artifact's app data moved was not read");
            s.site_sends.unmoved(aid.as_str());
            false
        }
    }
}

/// What a [`SiteSync`] has to do: send these artifacts their copies (with
/// `all`, every admitted artifact, and another pass over every artifact),
/// send these holders' rows where they were admitted, send these
/// artifacts their live drafts ([`push_drafts`]), and erase the artifacts
/// deleted.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Due {
    pub all: bool,
    pub artifacts: BTreeSet<String>,
    pub holders: BTreeSet<AccessOf>,
    pub drafts: BTreeSet<String>,
    pub deleted: BTreeSet<String>,
}

impl Due {
    fn is_empty(&self) -> bool {
        !self.all
            && self.artifacts.is_empty()
            && self.holders.is_empty()
            && self.drafts.is_empty()
            && self.deleted.is_empty()
    }

    fn merge(&mut self, other: Due) {
        self.all |= other.all;
        self.artifacts.extend(other.artifacts);
        self.holders.extend(other.holders);
        self.drafts.extend(other.drafts);
        self.deleted.extend(other.deleted);
    }

    /// What of `self` (what other flushes hold, [`Flying::due`]) `made`
    /// names: its artifacts, deleted or not, and its holders.
    fn within(self, made: &Due) -> Due {
        Due {
            all: self.all && made.all,
            artifacts: self
                .artifacts
                .into_iter()
                .filter(|a| made.artifacts.contains(a) || made.deleted.contains(a))
                .collect(),
            holders: self
                .holders
                .into_iter()
                .filter(|h| made.holders.contains(h))
                .collect(),
            // Drafts are sent apart from copies, and no request's answer
            // waits for them.
            drafts: BTreeSet::new(),
            deleted: BTreeSet::new(),
        }
    }
}

/// What the events a [`SiteSync`] heard made due, by event ID, the last
/// [`HEARD_LOG`] of those that made anything due: complete for the IDs past
/// `from`, and for none while `lagged` (the receiver fell behind and the
/// events it lost are not known yet).
#[derive(Default)]
struct Heard {
    log: VecDeque<(u64, Due)>,
    from: u64,
    lagged: bool,
}

impl Heard {
    /// Event `id` heard, making `due` due.
    fn note(&mut self, id: u64, due: &Due) {
        if self.lagged {
            // The events lost were those before this one.
            self.from = self.from.max(id.saturating_sub(1));
            self.lagged = false;
        }
        if due.is_empty() {
            return;
        }
        if self.log.len() >= HEARD_LOG
            && let Some((old, _)) = self.log.pop_front()
        {
            self.from = self.from.max(old);
        }
        self.log.push_back((id, due.clone()));
    }

    /// What the events published after event `mark` made due; `None` when
    /// that is no longer known in full.
    fn since(&self, mark: u64) -> Option<Due> {
        if self.lagged || mark < self.from {
            return None;
        }
        let mut made = Due::default();
        for (id, due) in self.log.iter().rev() {
            if *id <= mark {
                break;
            }
            made.merge(due.clone());
        }
        Some(made)
    }
}

/// The copies being sent, one at a time per artifact ([`Sends::hold`]):
/// a copy is read and sent while its artifact is held, so one read later
/// never arrives at the artifact's server before one read earlier. It also
/// keeps what is to be sent again though no event made it due
/// ([`Sends::again`]: a pull whose send failed, a copy sent before its app
/// data moved, a copy or an erase a flush left to the send that held its
/// artifact), which [`SiteSync`] takes as due; and it bounds each wait
/// ([`SEND_TIMEOUT`], [`HOLD_TIMEOUT`]) on its timer.
pub struct Sends {
    /// Each artifact held or waited for, with the number of the last whole
    /// copy its server took in while it was ([`Held::landed`]).
    held: Mutex<HashMap<String, Arc<tokio::sync::Mutex<u64>>>>,
    /// The artifacts' copies (`artifacts`) and erases (`deleted`) due
    /// again.
    again: Mutex<Due>,
    /// The artifacts whose app data did not move before their copy left
    /// ([`Sends::unmoved`]): due again after the flush that found them.
    unmoved: Mutex<BTreeSet<String>>,
    timer: Arc<dyn clax_realtime::questions::Sleeper>,
    /// This start's copy epoch (0 before the first copy) and the last
    /// number minted in it ([`Sends::mint`]).
    seq: Mutex<(u64, u64)>,
    /// Of each artifact, the live drafts its own server last took
    /// ([`push_drafts`]): each agent's handle and its revision's token. In
    /// memory alone: after a restart the next send is whole.
    drafts_sent: Mutex<HashMap<String, BTreeMap<String, String>>>,
}

impl Default for Sends {
    fn default() -> Self {
        Sends::on(Arc::new(clax_realtime::questions::TokioSleeper))
    }
}

/// Artifact `aid` held for one send ([`Sends::hold`]), let go when dropped.
pub struct Held<'a> {
    sends: &'a Sends,
    aid: String,
    guard: Option<tokio::sync::OwnedMutexGuard<u64>>,
}

impl Held<'_> {
    /// The number of the last whole copy of the artifact its server took
    /// in ([`SiteCopy::seq`]; `u64::MAX` once its server was erased),
    /// remembered while the artifact is held, waited for or pinned
    /// ([`Sends::pin`]); 0 when none was since.
    fn landed(&self) -> u64 {
        self.guard.as_deref().copied().unwrap_or(0)
    }

    /// Records that the artifact's server took in the whole copy numbered
    /// `seq`, or was erased (`u64::MAX`).
    fn land(&mut self, seq: u64) {
        if let Some(g) = self.guard.as_mut() {
            **g = (**g).max(seq);
        }
    }
}

/// Artifact `aid`'s entry among the sends kept while this lives
/// ([`Sends::pin`]).
struct Pinned<'a> {
    sends: &'a Sends,
    aid: String,
    slot: Option<Arc<tokio::sync::Mutex<u64>>>,
}

impl Drop for Pinned<'_> {
    fn drop(&mut self) {
        drop(self.slot.take());
        self.sends.forget_idle(&self.aid);
    }
}

/// Whether a flush waits for a send's hold: an outside request's does,
/// bounded; one after a call from an artifact's own server never does
/// (see the module docs' Who may wait on whom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Bounded,
    Never,
}

/// What a send that could not hold its artifact leaves due again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owe {
    Copy,
    Erase,
    Drafts,
}

fn timed_out(what: &str) -> CoreError {
    CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!("{what} did not end in time"),
    ))
}

/// The most either half of a copy's number holds (its epoch in the high
/// 32 bits, its count within the epoch in the low).
const MAX_COPY_HALF: u64 = u32::MAX as u64;

impl Sends {
    /// Sends whose waits are timed by `timer`.
    pub fn on(timer: Arc<dyn clax_realtime::questions::Sleeper>) -> Sends {
        Sends {
            held: Mutex::default(),
            again: Mutex::default(),
            unmoved: Mutex::default(),
            timer,
            seq: Mutex::default(),
            drafts_sent: Mutex::default(),
        }
    }

    /// The next copy's sequence ([`SiteCopy::seq`]), minted in the store
    /// read of its rows: this start's epoch
    /// ([`clax_store::Store::clax_copy_epoch_next`], taken at its first
    /// copy) in the high 32 bits, a count in the low: it grows with every
    /// copy, and across restarts.
    ///
    /// # Errors
    /// The store's, at the first copy of a start.
    pub fn mint(&self, st: &clax_store::Store) -> Result<u64> {
        let mut seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        // A new epoch at the first copy of this start, and once this
        // epoch's count is spent: a number never wraps.
        if seq.0 == 0 || seq.1 >= MAX_COPY_HALF {
            *seq = (st.clax_copy_epoch_next()?, 0);
        }
        if seq.0 > MAX_COPY_HALF {
            return Err(CoreError::invalid(
                "clax_copy_seq",
                format!("the copies' epoch {} does not fit a copy's number", seq.0),
            ));
        }
        seq.1 += 1;
        Ok((seq.0 << 32) | seq.1)
    }

    /// Moves the copies' sequence past `taken`, a number a server holds
    /// that this start has not reached ([`send_copy`]): a new epoch past
    /// `taken`'s, recorded ([`clax_store::Store::clax_copy_epoch_past`]).
    ///
    /// A `taken` no copy could carry (an epoch past it would not fit a
    /// number's high half: a server's record gone wrong) moves nothing:
    /// one server's wrong number must not renumber every clax's copies.
    ///
    /// # Errors
    /// The store's; `Invalid` (`clax_copy_seq`) for such a `taken`.
    pub fn overtake(&self, st: &clax_store::Store, taken: u64) -> Result<()> {
        if taken >> 32 >= MAX_COPY_HALF {
            return Err(CoreError::invalid(
                "clax_copy_seq",
                format!("a server holds a copy numbered {taken:#x}, which no copy could carry"),
            ));
        }
        let mut seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        if ((seq.0 << 32) | seq.1) > taken {
            return Ok(());
        }
        *seq = (st.clax_copy_epoch_past(taken >> 32)?, 0);
        Ok(())
    }

    /// The last copy number minted ([`Sends::mint`]), 0 before the first
    /// of this start: a copy numbered past it was minted after this call,
    /// and [`send_rows`] mints before it reads.
    fn minted(&self) -> u64 {
        let seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        (seq.0 << 32) | seq.1
    }

    fn lock_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<tokio::sync::Mutex<u64>>>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps artifact `aid`'s entry while the result lives, so what its
    /// server takes in meanwhile is still known to a hold made after
    /// ([`Held::landed`]).
    fn pin(&self, aid: &str) -> Pinned<'_> {
        let slot = self.lock_map().entry(aid.to_string()).or_default().clone();
        Pinned {
            sends: self,
            aid: aid.to_string(),
            slot: Some(slot),
        }
    }

    /// Forgets artifact `aid`'s entry when nothing holds, waits for or
    /// pins it.
    fn forget_idle(&self, aid: &str) {
        let mut map = self.lock_map();
        if map.get(aid).is_some_and(|l| Arc::strong_count(l) == 1) {
            map.remove(aid);
        }
    }

    fn lock_again(&self) -> std::sync::MutexGuard<'_, Due> {
        self.again.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes artifact `aid`'s copy due again for the flush after the one
    /// that runs (its app data did not move): the move is not tried twice
    /// in one flush ([`SiteSync::flush`] takes these when it ends).
    pub fn unmoved(&self, aid: &str) {
        self.unmoved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(aid.to_string());
    }

    fn take_unmoved(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.unmoved.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn any_unmoved(&self) -> bool {
        !self
            .unmoved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Makes artifact `aid`'s copy due again ([`SiteSync::flush`] sends it).
    pub fn again(&self, aid: &str) {
        self.lock_again().artifacts.insert(aid.to_string());
    }

    fn lock_drafts(&self) -> std::sync::MutexGuard<'_, HashMap<String, BTreeMap<String, String>>> {
        self.drafts_sent.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The live drafts artifact `aid`'s own server last took, if any was
    /// sent since this server started.
    fn drafts_sent(&self, aid: &str) -> Option<BTreeMap<String, String>> {
        self.lock_drafts().get(aid).cloned()
    }

    /// Notes that artifact `aid`'s own server took `now` as its live drafts.
    fn drafts_were_sent(&self, aid: &str, now: BTreeMap<String, String>) {
        self.lock_drafts().insert(aid.to_string(), now);
    }

    /// Forgets what artifact `aid`'s own server held (it was erased).
    fn drafts_forget(&self, aid: &str) {
        self.lock_drafts().remove(aid);
    }

    fn owe(&self, aid: &str, owe: Owe) {
        let mut again = self.lock_again();
        match owe {
            Owe::Copy => again.artifacts.insert(aid.to_string()),
            Owe::Erase => again.deleted.insert(aid.to_string()),
            Owe::Drafts => again.drafts.insert(aid.to_string()),
        };
    }

    /// Holds artifact `aid` once no other send holds it, waiting at most
    /// [`HOLD_TIMEOUT`].
    ///
    /// # Errors
    /// `Io` (timed out) when another send held it all that time.
    pub async fn hold(&self, aid: &str) -> Result<Held<'_>> {
        match self.hold_for(aid, Wait::Bounded, Owe::Copy).await? {
            Some(held) => Ok(held),
            None => Err(timed_out("a wait for another send of the artifact")),
        }
    }

    /// Holds artifact `aid` at once when no other send holds it; `None`
    /// otherwise, with nothing left due.
    fn try_hold(&self, aid: &str) -> Option<Held<'_>> {
        let lock = self.lock_map().entry(aid.to_string()).or_default().clone();
        match lock.try_lock_owned() {
            Ok(guard) => Some(self.held(aid, guard)),
            Err(_) => {
                self.forget_idle(aid);
                None
            }
        }
    }

    /// Holds artifact `aid` for a send: at once when no other send holds
    /// it; else, with [`Wait::Bounded`], once that one lets go, waiting at
    /// most [`HOLD_TIMEOUT`]; with [`Wait::Never`], not at all: `None`,
    /// with `owe` left due again for the send that holds it, which takes
    /// it once it lets go (the check and the mark are one step under the
    /// map's lock, which that send's let-go takes too).
    async fn hold_for(&self, aid: &str, wait: Wait, owe: Owe) -> Result<Option<Held<'_>>> {
        let lock = {
            let mut map = self.lock_map();
            let lock = map.entry(aid.to_string()).or_default().clone();
            if let Ok(guard) = lock.clone().try_lock_owned() {
                return Ok(Some(self.held(aid, guard)));
            }
            if wait == Wait::Never {
                self.owe(aid, owe);
                return Ok(None);
            }
            lock
        };
        let got =
            futures::future::select(Box::pin(lock.lock_owned()), self.timer.sleep(HOLD_TIMEOUT))
                .await;
        match got {
            futures::future::Either::Left((guard, _)) => Ok(Some(self.held(aid, guard))),
            futures::future::Either::Right(_) => {
                Err(timed_out("a wait for another send of the artifact"))
            }
        }
    }

    fn held(&self, aid: &str, guard: tokio::sync::OwnedMutexGuard<u64>) -> Held<'_> {
        Held {
            sends: self,
            aid: aid.to_string(),
            guard: Some(guard),
        }
    }

    /// `call` (a copy or an erase to an artifact's own server), failed when
    /// it has not ended within [`SEND_TIMEOUT`].
    ///
    /// # Errors
    /// `call`'s, or `Io` (timed out).
    pub async fn bounded<T>(
        &self,
        call: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        let call = std::pin::pin!(call);
        match futures::future::select(call, self.timer.sleep(SEND_TIMEOUT)).await {
            futures::future::Either::Left((out, _)) => out,
            futures::future::Either::Right(_) => {
                Err(timed_out("a call to an artifact's own server"))
            }
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.sends.forget_idle(&self.aid);
    }
}

/// The most events of one clax queued for its shell object; past it the
/// oldest are dropped, which its server finds as a gap (see the module
/// docs).
pub const RELAY_QUEUE: usize = 256;

/// Where each clax's relay numbering (its epoch and next sequence) is kept
/// across a rebuild of the instance's server (see the module docs). The
/// host supplies its own as `AppState::relay_marks` before the
/// [`SiteSync`] is made: the Worker's instance keeps them in its own
/// storage.
pub trait RelayMarks: Send + Sync {
    /// Clax `aid`'s epoch and next sequence as last kept, if any.
    fn load(&self, aid: &str) -> Option<(String, u64)>;
    /// Keeps clax `aid`'s epoch and next sequence.
    fn keep(&self, aid: &str, epoch: &str, next: u64);
    /// Forgets clax `aid`'s (its artifact was deleted).
    fn forget(&self, aid: &str);
}

/// [`RelayMarks`] in memory: they last as long as the process (the
/// daemon's, which relays nothing).
#[derive(Debug, Default)]
pub struct MemoryRelayMarks(Mutex<HashMap<String, (String, u64)>>);

impl RelayMarks for MemoryRelayMarks {
    fn load(&self, aid: &str) -> Option<(String, u64)> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(aid)
            .cloned()
    }

    fn keep(&self, aid: &str, epoch: &str, next: u64) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(aid.to_string(), (epoch.to_string(), next));
    }

    fn forget(&self, aid: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(aid);
    }
}

/// The events queued for each clax's shell object, numbered in the
/// clax's own sequence of its epoch (see the module docs).
pub struct Relays {
    /// The epoch a clax with no numbering kept starts.
    epoch: String,
    /// Each clax's epoch and next sequence.
    next: HashMap<String, (String, u64)>,
    /// The claxen numbered since their marks were last kept.
    touched: BTreeSet<String>,
    queued: BTreeMap<String, VecDeque<(u64, Relayed)>>,
    marks: Arc<dyn RelayMarks>,
    /// Whether the marks kept before speak no more: after a restart every
    /// clax starts this epoch.
    restarted: bool,
}

impl std::fmt::Debug for Relays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relays")
            .field("epoch", &self.epoch)
            .field("next", &self.next)
            .field("queued", &self.queued)
            .finish_non_exhaustive()
    }
}

impl Relays {
    /// Relays whose claxen with no kept numbering start epoch `epoch`,
    /// with nothing kept.
    pub fn new(epoch: String) -> Relays {
        Relays::with_marks(epoch, Arc::new(MemoryRelayMarks::default()))
    }

    /// Relays that go on with the numbering kept in `marks` (each clax's
    /// own epoch and sequence), a clax with none starting epoch `epoch`.
    pub fn with_marks(epoch: String, marks: Arc<dyn RelayMarks>) -> Relays {
        Relays {
            epoch,
            next: HashMap::new(),
            touched: BTreeSet::new(),
            queued: BTreeMap::new(),
            marks,
            restarted: false,
        }
    }

    /// Numbers and queues what of `e` the claxen's topics carry
    /// ([`clax_realtime::relay::relayed`]), dropping a clax's oldest past
    /// [`RELAY_QUEUE`]; [`Relays::keep`] keeps the numbering.
    pub fn hear(&mut self, e: &Event) {
        for (aid, r) in clax_realtime::relay::relayed(e) {
            if !self.next.contains_key(&aid) {
                let kept = (!self.restarted).then(|| self.marks.load(&aid)).flatten();
                let start = kept.unwrap_or_else(|| (self.epoch.clone(), 1));
                self.next.insert(aid.clone(), start);
            }
            let Some((_, next)) = self.next.get_mut(&aid) else {
                continue;
            };
            let seq = *next;
            *next += 1;
            self.touched.insert(aid.clone());
            let q = self.queued.entry(aid).or_default();
            q.push_back((seq, r));
            while q.len() > RELAY_QUEUE {
                q.pop_front();
            }
        }
    }

    /// Keeps the numbering of each clax numbered since the last keep: to
    /// call before any of its events is sent.
    pub fn keep(&mut self) {
        for aid in std::mem::take(&mut self.touched) {
            if let Some((epoch, next)) = self.next.get(&aid) {
                self.marks.keep(&aid, epoch, *next);
            }
        }
    }

    /// Forgets clax `aid`'s numbering and what is queued for it (its
    /// artifact was deleted, and its server erased).
    pub fn forget(&mut self, aid: &str) {
        self.next.remove(aid);
        self.touched.remove(aid);
        self.queued.remove(aid);
        self.marks.forget(aid);
    }

    /// Starts epoch `epoch` for every clax: what was heard may have been
    /// missed, so each clax's next batch is a gap at its server. What is
    /// queued is dropped with the old numbers, and the numbering kept
    /// before no longer speaks.
    pub fn restart(&mut self, epoch: String) {
        let marks = self.marks.clone();
        *self = Relays::with_marks(epoch, marks);
        self.restarted = true;
    }

    /// The claxen with events queued.
    pub fn waiting(&self) -> Vec<String> {
        self.queued
            .iter()
            .filter(|(_, q)| !q.is_empty())
            .map(|(a, _)| a.clone())
            .collect()
    }

    /// Takes clax `aid`'s queued events as one batch.
    pub fn take(&mut self, aid: &str) -> Option<RelayBatch> {
        let q = self.queued.remove(aid)?;
        let from = q.front()?.0;
        let epoch = self.next.get(aid)?.0.clone();
        Some(RelayBatch {
            artifact: aid.to_string(),
            epoch,
            from,
            events: q.into_iter().map(|(_, r)| r).collect(),
        })
    }

    /// Puts `batch`, which was not sent, back before what was queued since,
    /// unless its clax's epoch is over; the oldest past [`RELAY_QUEUE`]
    /// dropped.
    pub fn put_back(&mut self, batch: RelayBatch) {
        if self.next.get(&batch.artifact).map(|(e, _)| e) != Some(&batch.epoch) {
            return;
        }
        let q = self.queued.entry(batch.artifact).or_default();
        for (i, r) in batch.events.into_iter().enumerate().rev() {
            q.push_front((batch.from + i as u64, r));
        }
        while q.len() > RELAY_QUEUE {
            q.pop_front();
        }
    }
}

/// Keeps every artifact's own server in step with the instance (see the
/// module docs). It hears the instance's events from when it is made.
pub struct SiteSync {
    rx: Mutex<tokio::sync::broadcast::Receiver<clax_core::events::Stamped>>,
    /// The state's sends, whose copies and erases due again are taken as
    /// due.
    sends: Arc<Sends>,
    /// What is due and not yet sent: what a failed send left.
    due: Mutex<Due>,
    /// Whether a pass over every artifact runs, as last read or written;
    /// `None` before the store was read. Whether an erase is owed is never
    /// kept here: a deletion that owes one may publish no event.
    passing: Mutex<Option<bool>>,
    /// How many flushes hold work taken off the due list ([`Owed`]).
    owing: std::sync::atomic::AtomicUsize,
    /// What flushes took off the due list and still hold ([`Owed`]), for
    /// a flush that began after to catch up on ([`SiteSync::catch_up`]).
    flying: Mutex<Flying>,
    /// What the events heard made due, for a request's flush to know what
    /// changed while it was handled ([`SiteSync::flush_since`]).
    heard: Mutex<Heard>,
    /// The events queued for the claxen's shell objects ([`Relays`]).
    relays: Mutex<Relays>,
    /// The relays being sent, one at a time per clax, held apart from the
    /// copies' sends (see the module docs' Who may wait on whom).
    relay_sends: Sends,
}

/// What flushes took off the due list and still hold, each with how many
/// hold it: the artifacts (copies and erases alike), the holders, and
/// whether every admitted artifact is.
#[derive(Default)]
struct Flying {
    artifacts: BTreeMap<String, usize>,
    holders: BTreeMap<AccessOf, usize>,
    all: usize,
}

impl Flying {
    fn count<K: Ord + Clone>(m: &mut BTreeMap<K, usize>, k: &K, up: bool) {
        if up {
            *m.entry(k.clone()).or_default() += 1;
        } else if let Some(n) = m.get_mut(k) {
            *n -= 1;
            if *n == 0 {
                m.remove(k);
            }
        }
    }

    /// Counts `due` as held (`up`) or no longer held.
    fn add(&mut self, due: &Due, up: bool) {
        if due.all {
            self.all = if up {
                self.all + 1
            } else {
                self.all.saturating_sub(1)
            };
        }
        for a in due.artifacts.iter().chain(&due.deleted) {
            Self::count(&mut self.artifacts, a, up);
        }
        for h in &due.holders {
            Self::count(&mut self.holders, h, up);
        }
    }

    /// What is held, as due: the deleted among `artifacts`.
    fn due(&self) -> Due {
        Due {
            all: self.all > 0,
            artifacts: self.artifacts.keys().cloned().collect(),
            holders: self.holders.keys().cloned().collect(),
            drafts: BTreeSet::new(),
            deleted: BTreeSet::new(),
        }
    }
}

impl SiteSync {
    /// A sync of `s`'s artifacts, hearing its events from now.
    pub fn new(s: &crate::state::AppState) -> SiteSync {
        SiteSync {
            rx: Mutex::new(s.events.subscribe()),
            sends: s.site_sends.clone(),
            due: Mutex::new(Due::default()),
            passing: Mutex::new(None),
            owing: std::sync::atomic::AtomicUsize::new(0),
            flying: Mutex::default(),
            heard: Mutex::default(),
            relays: Mutex::new(Relays::with_marks(
                clax_core::ids::new_ulid(),
                s.relay_marks.clone(),
            )),
            relay_sends: Sends::on(s.site_sends.timer.clone()),
        }
    }

    fn lock_relays(&self) -> std::sync::MutexGuard<'_, Relays> {
        self.relays.lock().unwrap_or_else(|e| e.into_inner())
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
    /// and, apart from its copy, its live drafts (`Drafts`: a revision, an
    /// end, an idle sweep),
    /// however the write arrived (a request, a tool call on `/mcp`, a
    /// site request the instance was handed). These are what the site
    /// routes and the page runtime read of the copy, and what a site room
    /// socket checks again on.
    pub fn hear(e: &Event, due: &mut Due) {
        match e {
            Event::ArtifactDeleted { artifact_id } => {
                due.deleted.insert(artifact_id.clone());
            }
            Event::Drafts { artifact_id, .. } => {
                due.drafts.insert(artifact_id.clone());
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

    fn lock_flying(&self) -> std::sync::MutexGuard<'_, Flying> {
        self.flying.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// [`SiteSync::take`], owed ([`Owed`]) and counted as held in the same
    /// step; with `watch`, what other flushes held just before is put in
    /// it.
    fn take_owed(&self, watch: Option<&mut Due>) -> Owed<'_> {
        let mut flying = self.lock_flying();
        if let Some(w) = watch {
            *w = flying.due();
        }
        let due = self.take();
        flying.add(&due, true);
        drop(flying);
        Owed::held(self, due)
    }

    /// Whether something is still due (heard and not yet flushed, taken by
    /// a flush still running, or a send failed, timed out or was left to
    /// the send that held its artifact): the host comes back soon.
    pub fn behind(&self) -> bool {
        self.owing.load(std::sync::atomic::Ordering::SeqCst) > 0
            || !self.lock_due().is_empty()
            || !self.sends.lock_again().is_empty()
            || self.sends.any_unmoved()
            || !self.rx.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
            || !self.lock_relays().waiting().is_empty()
    }

    /// Which of what [`SiteSync::behind`] reads is not empty, by name:
    /// `owing` (work a flush holds), `due`, `again`, `unmoved`, `events`
    /// (heard and not yet taken) and `relays` (claxen with events queued),
    /// with what each holds. For a test to say what it expects left.
    #[doc(hidden)]
    pub fn behind_by(&self) -> Vec<String> {
        let mut by = Vec::new();
        let owing = self.owing.load(std::sync::atomic::Ordering::SeqCst);
        if owing > 0 {
            by.push(format!("owing {owing}"));
        }
        let due = self.lock_due();
        if !due.is_empty() {
            by.push(format!("due {due:?}"));
        }
        drop(due);
        let again = self.sends.lock_again();
        if !again.is_empty() {
            by.push(format!("again {again:?}"));
        }
        drop(again);
        if self.sends.any_unmoved() {
            by.push("unmoved".to_string());
        }
        let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        if !rx.is_empty() {
            by.push(format!("events {}", rx.len()));
        }
        drop(rx);
        let waiting = self.lock_relays().waiting();
        if !waiting.is_empty() {
            by.push(format!("relays {waiting:?}"));
        }
        by
    }

    /// What the events heard since the last flush made due, with what a
    /// failed send left and what is due again; a receiver that fell behind
    /// makes every admitted artifact due, and another pass. The events the
    /// claxen's topics carry are queued for their shell objects
    /// ([`Relays::hear`]), their numbering kept before any is sent, and a
    /// receiver that fell behind starts a new relay epoch.
    fn take(&self) -> Due {
        self.take_with(true)
    }

    /// [`SiteSync::take`]; without `relay`, nothing is queued for the
    /// claxen's shell objects (this server's own hub carries every topic).
    fn take_with(&self, relay: bool) -> Due {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut due = std::mem::take(&mut *self.lock_due());
        due.merge(std::mem::take(&mut *self.sends.lock_again()));
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut heard = self.heard.lock().unwrap_or_else(|e| e.into_inner());
        let mut relays = self.lock_relays();
        loop {
            match rx.try_recv() {
                Ok(e) => {
                    let mut made = Due::default();
                    Self::hear(&e.event, &mut made);
                    heard.note(e.id, &made);
                    due.merge(made);
                    if relay {
                        relays.hear(&e.event);
                    }
                }
                Err(TryRecvError::Lagged(_)) => {
                    due.all = true;
                    heard.lagged = true;
                    relays.restart(clax_core::ids::new_ulid());
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        // Before any of them is sent: a server built anew goes on from here.
        relays.keep();
        due
    }

    /// Sends what is due to the artifacts' own servers and erases the
    /// deleted ones', after an outside request (before its answer leaves)
    /// or from the alarm: a send that holds an artifact is waited for, at
    /// most [`HOLD_TIMEOUT`]. It goes on while a round sent something and
    /// something is due, at most [`FLUSH_ROUNDS`] rounds, so what became
    /// due while a copy was in flight goes before it returns, or stays due
    /// with the alarm set. What fails, times out or is not reached stays
    /// due ([`SiteSync::behind`]), also when the flush itself is dropped.
    /// What another flush holds is that flush's to send or give back: this
    /// one, of no request's change (the alarm's, a socket message's, a
    /// push's), catches up on none of it.
    pub async fn flush(&self, s: &crate::state::AppState) {
        self.flush_with(s, Wait::Bounded, None).await;
    }

    /// Where the instance's events stand ([`clax_core::EventBus::last_id`]):
    /// taken before a request is handled, for [`SiteSync::flush_since`].
    pub fn mark(&self, s: &crate::state::AppState) -> u64 {
        s.events.last_id()
    }

    /// [`SiteSync::flush`] after a request handled from `mark`
    /// ([`SiteSync::mark`]), before its answer leaves: then it catches up
    /// ([`SiteSync::catch_up`]) on what the events published since `mark`
    /// made due that other flushes held taken when it began, so what the
    /// request changed is its artifacts' servers' when it returns, even
    /// when another flush took it first. A request that published no such
    /// event (a read, a refused write) waits on no other flush's send. The
    /// events of other requests handled meanwhile fall in that window too.
    /// When the sync no longer knows every event since `mark` ([`HEARD_LOG`]
    /// events since, or its receiver fell behind), it catches up on all
    /// that other flushes hold: a change of the request's may be among
    /// them, neither sent nor due.
    pub async fn flush_since(&self, s: &crate::state::AppState, mark: u64) {
        self.flush_with(s, Wait::Bounded, Some(mark)).await;
    }

    /// [`SiteSync::flush`] for a call from an artifact's own server
    /// (`clax_link`), run after its answer: it never waits for a send's
    /// hold, and catches up on nothing. An artifact another send holds is left due, for that send's
    /// request's flush or the alarm (see the module docs' Who may wait on
    /// whom).
    pub async fn flush_for_clax(&self, s: &crate::state::AppState) {
        self.flush_with(s, Wait::Never, None).await;
    }

    /// Sends artifact `aid`'s whole copy now, read after this call, due
    /// or not, waiting for another send of it (at most [`HOLD_TIMEOUT`],
    /// then at most [`SEND_TIMEOUT`] for its own): for a handed site
    /// request that wrote to `aid`, so that `aid`'s server holds what it
    /// wrote before it is answered, even when another flush took the write
    /// off the due list first (the copies' sequence keeps the extra one
    /// harmless). Only `aid` is owed by this call: everything else it
    /// heard goes straight back to the due list, for any other flush. The
    /// send it waits for waits on nothing that waits on the instance (see
    /// the module docs' Who may wait on whom). What fails stays due.
    pub async fn flush_one(&self, s: &crate::state::AppState, aid: &str) {
        if s.site_host.served_here() {
            return;
        }
        let mut one = Due::default();
        one.artifacts.insert(aid.to_string());
        {
            let mut flying = self.lock_flying();
            let mut heard = self.take();
            let deleted = heard.deleted.contains(aid);
            heard.artifacts.remove(aid);
            self.lock_due().merge(heard);
            if deleted {
                return;
            }
            flying.add(&one, true);
        }
        let mut owed = Owed::held(self, one);
        let one = aid.to_string();
        let sent = match s
            .store
            .call(move |st| st.clax_admissions(Some(&[one])))
            .await
        {
            Ok(list) => send_rows(s, aid, list, true, Wait::Bounded, None).await,
            Err(e) => Err(e),
        };
        match sent {
            Ok(_) => {
                owed.due.artifacts.remove(aid);
            }
            Err(e) => {
                tracing::warn!(artifact = aid, error = %e, "an artifact's own site was not brought up to date");
            }
        }
    }

    async fn flush_with(&self, s: &crate::state::AppState, wait: Wait, since: Option<u64>) {
        if s.site_host.served_here() {
            // Nothing is handed off: what is heard is dropped, and nothing
            // is relayed.
            drop(self.take_with(false));
            return;
        }
        // What a copy minted after this point was read after: past every
        // change made before the flush began.
        let floor = self.sends.minted();
        // What other flushes held taken when this one began.
        let mut watch = Due::default();
        // What a round could not send, owed back when the flush ends and
        // counted as held until then, so a request's flush catches up on
        // it meanwhile.
        let mut left = Owed::held(self, Due::default());
        for i in 0..FLUSH_ROUNDS {
            let first = i == 0 && since.is_some();
            let mut round = self.take_owed(first.then_some(&mut watch));
            if round.due.is_empty() {
                break;
            }
            if round.due.all {
                match s.store.call(|st| st.clax_sync_restart()).await {
                    Ok(()) => *self.lock_passing() = Some(true),
                    Err(e) => {
                        tracing::warn!(error = %e, "another pass over every artifact was not started")
                    }
                }
            }
            // A deleted artifact's streams hear of its deletion before its
            // server is erased; then it is sent nothing more.
            let deleted = round.due.deleted.clone();
            for aid in &deleted {
                self.send_relays_of(s, aid, wait).await;
            }
            let sent = send_due(s, &mut round.due, wait).await;
            {
                let mut relays = self.lock_relays();
                for aid in deleted.iter().filter(|a| !round.due.deleted.contains(*a)) {
                    relays.forget(aid);
                }
            }
            // Counted in `left` before the round stops counting it.
            left.hold(std::mem::take(&mut round.due));
            if !sent {
                break;
            }
        }
        if let Some(mark) = since {
            let made = self
                .heard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .since(mark);
            // Unknown in full: all that other flushes hold.
            let watch = match made {
                Some(made) => watch.within(&made),
                None => watch,
            };
            let mut failed = Due::default();
            self.catch_up(s, watch, floor, &mut failed).await;
            left.hold(failed);
        }
        // An artifact whose app data did not move is due for the next
        // flush, not tried again in this one.
        left.due.artifacts.extend(self.sends.take_unmoved());
        // Last, the claxen's events, but for those whose copy is still due.
        let held = self.copies_due(&left.due);
        self.send_relays(s, &held, wait).await;
    }

    /// The artifacts whose copy is still due, after a flush that leaves
    /// `left` owed: `left`'s, what is on the due list or due again, and
    /// what other flushes hold; `None` while every admitted artifact's
    /// copy is.
    fn copies_due(&self, left: &Due) -> Option<BTreeSet<String>> {
        let mut held = left.artifacts.clone();
        let due = self.lock_due();
        let again = self.sends.lock_again();
        let flying = self.lock_flying();
        if left.all || due.all || again.all || flying.all > 0 {
            return None;
        }
        held.extend(due.artifacts.iter().cloned());
        held.extend(again.artifacts.iter().cloned());
        held.extend(flying.artifacts.keys().cloned());
        Some(held)
    }

    /// Sends each clax's queued events to its shell object, a batch each,
    /// one send at a time per clax so batches arrive in order. A clax in
    /// `held`, whose copy is still due ([`SiteSync::copies_due`]; every
    /// clax with `None`), keeps its events queued until a flush delivered
    /// its copy.
    async fn send_relays(
        &self,
        s: &crate::state::AppState,
        held: &Option<BTreeSet<String>>,
        wait: Wait,
    ) {
        let Some(held) = held else {
            return;
        };
        let waiting = self.lock_relays().waiting();
        for aid in waiting.into_iter().filter(|a| !held.contains(a)) {
            self.send_relays_of(s, &aid, wait).await;
        }
    }

    /// Sends clax `aid`'s queued events, if any, as one batch, once its
    /// relay send is held: with [`Wait::Never`] only when no other send
    /// holds it, else waiting at most [`HOLD_TIMEOUT`]; the call bounded
    /// ([`SEND_TIMEOUT`]). A batch that fails is put back, first; what a
    /// hold not had leaves queued, for the next flush or the alarm.
    async fn send_relays_of(&self, s: &crate::state::AppState, aid: &str, wait: Wait) {
        let Ok(id) = ArtifactId::parse(aid) else {
            self.lock_relays().take(aid);
            return;
        };
        let held = match wait {
            Wait::Never => self.relay_sends.try_hold(aid),
            Wait::Bounded => self.relay_sends.hold(aid).await.ok(),
        };
        let Some(_one) = held else {
            return;
        };
        // Taken under the hold: a send started earlier took its own
        // events before this one's.
        let Some(batch) = self.lock_relays().take(aid) else {
            return;
        };
        if let Err(e) = self
            .relay_sends
            .bounded(s.site_host.relay(&id, batch.clone()))
            .await
        {
            tracing::warn!(artifact = aid, error = %e, "a clax's events were not relayed; they are sent again");
            self.lock_relays().put_back(batch);
        }
    }

    /// Makes sure each artifact `watch` names (what other flushes held
    /// taken when this flush began, of what changed while its request was
    /// handled ([`SiteSync::flush_since`]): artifacts, and those the holders it
    /// names were admitted to, a person's own admitted artifacts and with
    /// `all` every admitted artifact) holds a whole copy minted after
    /// `floor`: a change made before the flush began may be among them,
    /// taken off the due list by that other flush and not yet sent. For
    /// each, once its send is held (bounded, [`HOLD_TIMEOUT`]), the copy
    /// its server took in last while it was held, waited for or pinned
    /// ([`Held::landed`]) does when it was minted after `floor`; else one
    /// read now is sent (a deleted artifact's server is erased). Each is
    /// caught up once. What fails or times out is put in `left`, owed back
    /// as due.
    async fn catch_up(&self, s: &crate::state::AppState, watch: Due, floor: u64, left: &mut Due) {
        if watch.is_empty() {
            return;
        }
        // What lands for them meanwhile is remembered.
        let _pins: Vec<Pinned<'_>> = watch
            .artifacts
            .iter()
            .map(|a| s.site_sends.pin(a))
            .collect();
        let mut artifacts = watch.artifacts;
        if watch.all || !watch.holders.is_empty() {
            let holders: Vec<AccessOf> = watch.holders.iter().cloned().collect();
            let all = watch.all;
            let read = s
                .store
                .call(move |st| {
                    let mut of = BTreeSet::new();
                    if all {
                        of.extend(st.clax_admissions(None)?.into_iter().map(|a| a.artifact_id));
                    }
                    for h in &holders {
                        let list = match h {
                            AccessOf::Person(pid) => {
                                of.extend(st.clax_admitted_made_by(pid)?);
                                st.clax_admissions_of_person(pid)?
                            }
                            AccessOf::Browser(sha) => st.clax_admissions_of_browser(sha)?,
                            AccessOf::Named(pid) => admissions_named(st, pid)?,
                        };
                        of.extend(list.into_iter().map(|a| a.artifact_id));
                    }
                    Ok(of)
                })
                .await;
            match read {
                Ok(of) => artifacts.extend(of),
                Err(e) => {
                    tracing::warn!(error = %e, "the admissions of whose reading another flush holds were not read");
                    left.holders.extend(watch.holders);
                    left.all |= watch.all;
                }
            }
        }
        for aid in artifacts {
            let id = aid.clone();
            let sent = match s
                .store
                .call(move |st| st.clax_admissions(Some(&[id])))
                .await
            {
                Ok(list) => send_rows(s, &aid, list, true, Wait::Bounded, Some(floor)).await,
                Err(e) => Err(e),
            };
            if let Err(e) = sent {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact another flush held was not brought up to date");
                left.artifacts.insert(aid);
            }
        }
    }

    /// When the host wants its alarm for [`SiteSync::pass`], by the
    /// store's clock: now while a pass over every artifact runs, else when
    /// the next owed erase is due ([`clax_store::Store::clax_erase_next_try`]:
    /// one that failed waits); `None` when neither. Whether a pass runs is
    /// read from the store once, then is what the pass last wrote; the
    /// owed erases are read from the store each time (one read of an
    /// index), as some deletions that owe one publish no event (a draft
    /// deleted for good).
    pub async fn pass_due(
        &self,
        s: &crate::state::AppState,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        if s.site_host.served_here() {
            return None;
        }
        let known = *self.lock_passing();
        let read = s
            .store
            .call(move |st| {
                let running = match known {
                    Some(r) => r,
                    None => st.clax_sync_state()?.after.is_some(),
                };
                Ok((running, st.clax_erase_next_try()?))
            })
            .await;
        let now = s.store.now_utc();
        match read {
            Ok((running, next)) => {
                *self.lock_passing() = Some(running);
                if running { Some(now) } else { next }
            }
            // Unknown: the alarm comes back and reads again.
            Err(_) => Some(now),
        }
    }

    /// Whether [`SiteSync::pass`] has work now ([`SiteSync::pass_due`]).
    pub async fn passing(&self, s: &crate::state::AppState) -> bool {
        let due = self.pass_due(s).await;
        due.is_some_and(|t| t <= s.store.now_utc())
    }

    /// Erases at most `limit` of the deleted artifacts' own servers whose
    /// erase is owed ([`clax_store::Store::clax_erases_owed`]), then sends
    /// the next batch of at most `limit` artifacts of the running pass
    /// their copies (each with its admitted holders'), in ID order, and
    /// records how far it got; the pass ends, recorded, once a batch
    /// reaches the last artifact. A send that fails stops the batch where
    /// it is, and the next call resumes there. Whether a pass still runs
    /// or an erase is still owed.
    pub async fn pass(&self, s: &crate::state::AppState, limit: usize) -> bool {
        if !self.passing(s).await {
            return false;
        }
        let erasing = self.erase_owed(s, limit).await;
        let running = self.pass_batch(s, limit).await;
        *self.lock_passing() = Some(running);
        erasing || running
    }

    /// [`SiteSync::pass`]'s erases, of those due now: whether more may be
    /// due. One that fails is put off ([`clax_store::Store::clax_erase_failed`])
    /// and the next one is tried.
    async fn erase_owed(&self, s: &crate::state::AppState, limit: usize) -> bool {
        let owed = match s.store.call(move |st| st.clax_erases_owed(limit)).await {
            Ok(owed) => owed,
            Err(e) => {
                tracing::warn!(error = %e, "the erases owed were not read");
                return true;
            }
        };
        // A pass of none (a limit of 0) lists none and leaves none more.
        let more = limit > 0 && owed.len() >= limit;
        for aid in owed {
            let erased = match ArtifactId::parse(&aid) {
                Ok(id) => erase_one(s, &id, Wait::Bounded).await.map(drop),
                // Never an artifact's ID: nothing to erase.
                Err(_) => {
                    let forget = aid.clone();
                    s.store.call(move |st| st.clax_forget(&forget)).await
                }
            };
            if let Err(e) = erased {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a deleted artifact's own site was not erased; it is tried again later");
                let id = aid.clone();
                if let Err(e) = s.store.call(move |st| st.clax_erase_failed(&id)).await {
                    tracing::warn!(artifact = aid.as_str(), error = %e, "a failed erase was not put off");
                }
            }
        }
        more
    }

    /// [`SiteSync::pass`]'s copies: whether the pass still runs.
    async fn pass_batch(&self, s: &crate::state::AppState, limit: usize) -> bool {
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
            Ok(None) => return false,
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
        running
    }
}

/// What a flush took off the due list and has not sent yet: owed back to
/// its [`SiteSync`] when dropped, so a flush that is dropped, fails or
/// times out leaves it due.
struct Owed<'a> {
    sync: &'a SiteSync,
    due: Due,
    /// What it was counted as holding ([`SiteSync::take_owed`]), counted
    /// no longer when it is dropped.
    flying: Due,
}

impl<'a> Owed<'a> {
    /// Counted as behind ([`SiteSync::behind`]) while it lives.
    fn new(sync: &'a SiteSync, due: Due) -> Owed<'a> {
        sync.owing.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Owed {
            sync,
            due,
            flying: Due::default(),
        }
    }

    /// [`Owed::new`] for `due`, already counted as held ([`Flying`]).
    fn held(sync: &'a SiteSync, due: Due) -> Owed<'a> {
        let mut owed = Owed::new(sync, due);
        owed.flying = owed.due.clone();
        owed
    }

    /// Owes `more` too, counted as held ([`Flying`]): what it counts
    /// already is not counted twice, so its drop leaves the count as it
    /// found it.
    fn hold(&mut self, more: Due) {
        let fresh = Due {
            all: more.all && !self.flying.all,
            artifacts: more
                .artifacts
                .difference(&self.flying.artifacts)
                .cloned()
                .collect(),
            holders: more
                .holders
                .difference(&self.flying.holders)
                .cloned()
                .collect(),
            // Drafts are not counted as held ([`Flying`]).
            drafts: BTreeSet::new(),
            deleted: more
                .deleted
                .difference(&self.flying.deleted)
                .cloned()
                .collect(),
        };
        if !fresh.is_empty() {
            self.sync.lock_flying().add(&fresh, true);
            self.flying.merge(fresh);
        }
        self.due.merge(more);
    }
}

impl Drop for Owed<'_> {
    fn drop(&mut self) {
        // Back on the due list before it stops counting as held.
        let due = std::mem::take(&mut self.due);
        if !due.is_empty() {
            self.sync.lock_due().merge(due);
        }
        let flying = std::mem::take(&mut self.flying);
        if !flying.is_empty() {
            self.sync.lock_flying().add(&flying, false);
        }
        self.sync
            .owing
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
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
/// deleted (then `found` is false). It waits for another send of the
/// artifact, bounded ([`HOLD_TIMEOUT`]), as the copy must have arrived
/// when it answers.
///
/// # Errors
/// The store's and the site host's, and a wait or a send that timed out:
/// the copy is left due ([`Sends::again`]), so the instance's next flush
/// sends it.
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
    let found = match send_rows(s, aid.as_str(), list, true, Wait::Bounded, None).await {
        Ok(found) => found.unwrap_or(false),
        Err(e) => {
            s.site_sends.again(aid.as_str());
            return Err(e);
        }
    };
    Ok(Pulled { found, complete })
}

/// Erases deleted artifact `id`'s own server and forgets its admissions
/// and its owed erase
/// (an erase is idempotent): `Ok(true)` once done,
/// `Ok(false)` when another send holds it and `wait` is [`Wait::Never`]
/// (the erase is left due again for that send's request).
async fn erase_one(s: &crate::state::AppState, id: &ArtifactId, wait: Wait) -> Result<bool> {
    let Some(mut one) = s.site_sends.hold_for(id.as_str(), wait, Owe::Erase).await? else {
        return Ok(false);
    };
    s.site_sends.bounded(s.site_host.erase(id)).await?;
    one.land(u64::MAX);
    s.site_sends.drafts_forget(id.as_str());
    let forget = id.as_str().to_string();
    s.store.call(move |st| st.clax_forget(&forget)).await?;
    Ok(true)
}

/// The admissions of the person, guest or owner whose public ID is `pid`
/// (renamed: `AccessOf::Named`), to send their rows again where they were
/// admitted.
fn admissions_named(st: &clax_store::Store, pid: &str) -> Result<Vec<Admission>> {
    if st.owner_public_id()?.as_deref() == Some(pid) {
        return Ok(st
            .clax_admissions(None)?
            .into_iter()
            .filter(|a| a.holder == Holder::Owner)
            .collect());
    }
    st.clax_admissions_of_person(pid)
}

/// Sends `due` (see [`SiteSync::flush`]), taking out of it what is done or
/// left to the send that holds its artifact: what stays in it is still
/// owed. Whether it sent or erased anything.
async fn send_due(s: &crate::state::AppState, due: &mut Due, wait: Wait) -> bool {
    let mut sent = false;
    // Artifacts whose holders' rows failed: their whole copy is owed, sent
    // by a later round rather than tried again at once.
    let mut failed = BTreeSet::new();
    for aid in due.deleted.clone() {
        let Ok(id) = ArtifactId::parse(&aid) else {
            due.deleted.remove(&aid);
            continue;
        };
        // After every copy read before it, as copies are sent ([`Sends`]).
        match erase_one(s, &id, wait).await {
            Ok(done) => {
                sent |= done;
                due.deleted.remove(&aid);
            }
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a deleted artifact's own site was not erased");
            }
        }
    }
    for aid in due.drafts.clone() {
        let Ok(id) = ArtifactId::parse(&aid) else {
            due.drafts.remove(&aid);
            continue;
        };
        if due.deleted.contains(&aid) {
            due.drafts.remove(&aid);
            continue;
        }
        match push_drafts_with(s, &id, false, wait).await {
            // Sent, or left due again for the send that holds it.
            Ok(_) => {
                due.drafts.remove(&aid);
            }
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not sent its drafts");
            }
        }
    }
    let deleted = due.deleted.clone();
    due.artifacts.retain(|a| !deleted.contains(a));
    if due.all {
        // Every admitted artifact at once, for its holders; the pass sends
        // the rest.
        match s.store.call(|st| st.clax_admissions(None)).await {
            Ok(all) => {
                due.artifacts.extend(
                    all.into_iter()
                        .map(|a| a.artifact_id)
                        .filter(|a| !deleted.contains(a)),
                );
                due.all = false;
            }
            Err(e) => tracing::warn!(error = %e, "the admitted artifacts were not read"),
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
                        // A name changed: their rows alone, nothing whole.
                        AccessOf::Named(pid) => admissions_named(st, pid)?,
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
                due.artifacts
                    .extend(whole.into_iter().filter(|a| !deleted.contains(a)));
                for (aid, list) in by {
                    if due.artifacts.contains(&aid) || deleted.contains(&aid) {
                        continue;
                    }
                    match send_rows(s, &aid, list, false, wait, None).await {
                        Ok(Some(_)) => sent = true,
                        // Its whole copy is due again, for the send that
                        // holds it.
                        Ok(None) => {}
                        Err(e) => {
                            tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not sent its holders' rows");
                            failed.insert(aid);
                        }
                    }
                }
                // Sent, or owed as a whole copy.
                due.holders.clear();
            }
            Err(e) => {
                tracing::warn!(error = %e, "the admissions of whose reading changed were not read");
            }
        }
    }
    for aid in due.artifacts.clone() {
        let id = aid.clone();
        let done = match s
            .store
            .call(move |st| st.clax_admissions(Some(&[id])))
            .await
        {
            Ok(list) => send_rows(s, &aid, list, true, wait, None).await,
            Err(e) => Err(e),
        };
        match done {
            Ok(found) => {
                sent |= found.is_some();
                due.artifacts.remove(&aid);
            }
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not brought up to date");
            }
        }
    }
    due.artifacts.extend(failed);
    sent
}

/// Sends artifact `aid`'s rows and those of its admitted holders `list`
/// to its own server, then forgets each admission whose browser session
/// the instance no longer holds (its holder's room sockets ended with it
/// there too). An artifact the instance does not hold is sent nothing:
/// one it held and purged, with admissions left, is erased there. It waits
/// for another send of the artifact, bounded.
async fn resend(s: &crate::state::AppState, aid: &str, list: Vec<Admission>) -> Result<()> {
    send_rows(s, aid, list, true, Wait::Bounded, None)
        .await
        .map(drop)
}

/// [`resend`], with the artifact's own rows only when `whole`: without
/// them, the holders' rows alone are sent (their reading changed, the
/// artifact did not). Whether the instance holds the artifact (and so
/// sent something); `None` when another send holds it and `wait` is
/// [`Wait::Never`]: its whole copy is left due again for that send's
/// request. A deleted artifact is sent nothing: its server is erased
/// (again: an erase is idempotent) and its admissions forgotten, so
/// nothing about it is left due. With `after`, nothing is sent when its
/// server took in a whole copy minted after it, or was erased, while the
/// artifact was held, waited for or pinned ([`Held::landed`]).
async fn send_rows(
    s: &crate::state::AppState,
    aid: &str,
    list: Vec<Admission>,
    whole: bool,
    wait: Wait,
    after: Option<u64>,
) -> Result<Option<bool>> {
    let id = ArtifactId::parse(aid).map_err(|_| CoreError::NotFound)?;
    if whole {
        // A move that failed leaves the artifact due again; the copy goes
        // now all the same.
        let _ = move_app_data(s, &id).await;
        // Its access record is in its store before its server serves from
        // the copy, so the server's app object finds it there; one that
        // did not move is moved when that server asks for it.
        if let Err(e) = s.access.ensure_moved(&id).await
            && !matches!(e, CoreError::NotFound)
        {
            tracing::warn!(artifact = aid, error = %e, "a clax's access record did not move before its copy");
        }
    }
    let Some(mut one) = s.site_sends.hold_for(aid, wait, Owe::Copy).await? else {
        return Ok(None);
    };
    if after.is_some_and(|floor| one.landed() > floor) {
        return Ok(Some(true));
    }
    let lookup = id.clone();
    let admitted = !list.is_empty();
    let sends = s.site_sends.clone();
    let read = s
        .store
        .call(move |st| {
            // Minted before the rows are read, so a number past a flush's
            // floor ([`Sends::minted`]) is a read after it began.
            let seq = sends.mint(st)?;
            if st.clax_deleted(&lookup)? {
                return Ok(None);
            }
            let mut rows = if whole {
                vec![st.export_clax(&lookup)?]
            } else {
                Vec::new()
            };
            // From the first whole copy on, the artifact's deletion owes
            // its server an erase.
            if whole && !st.clax_object_was_made(&lookup)? {
                st.clax_object_made(&lookup)?;
            }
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
            Ok(Some((rows, ended, seq)))
        })
        .await;
    let (rows, ended, seq) = match read {
        Ok(Some(r)) => r,
        Ok(None) => {
            s.site_sends.bounded(s.site_host.erase(&id)).await?;
            one.land(u64::MAX);
            let forget = aid.to_string();
            s.store.call(move |st| st.clax_forget(&forget)).await?;
            return Ok(Some(false));
        }
        Err(CoreError::NotFound) if admitted => {
            s.site_sends.bounded(s.site_host.erase(&id)).await?;
            one.land(u64::MAX);
            let forget = aid.to_string();
            s.store.call(move |st| st.clax_forget(&forget)).await?;
            return Ok(Some(false));
        }
        // Never made (a request naming an ID no artifact has), or gone
        // with nothing admitted: no object to make or erase.
        Err(CoreError::NotFound) => return Ok(Some(false)),
        Err(e) => return Err(e),
    };
    let copy = SiteCopy {
        artifact: aid.to_string(),
        keys: s.clax_visitor_keys(&id),
        rows,
        seq,
    };
    send_copy(s, &id, copy).await?;
    if whole {
        one.land(seq);
    }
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
    Ok(Some(true))
}

/// Takes `batch`, the instance's events of the clax `s` serves, in on its
/// shell object (see the module docs): what `order` (its place in the
/// instance's sequence) did not take already goes to its hub, never its
/// bus (its own listeners, which tell the instance of document changes,
/// must not hear the instance's own), after a `resync` of every topic when
/// events were lost before it. It calls nothing of the instance's.
///
/// # Errors
/// `invalid` for a batch of another artifact than `aid`.
pub fn relay_in(
    s: &crate::state::AppState,
    order: &mut RelayOrder,
    aid: &str,
    batch: RelayBatch,
) -> Result<()> {
    if batch.artifact != aid {
        return Err(CoreError::invalid(
            "relay",
            "a batch of another artifact's events",
        ));
    }
    let taken = order.take(batch);
    if taken.gap {
        s.stream.resync_every_topic();
    }
    for r in taken.events {
        s.stream.dispatch(&r.into_event(aid));
    }
    Ok(())
}

/// Shows on artifact `aid`'s presence, kept by its own server `s`, the
/// name each person listed there has in the server's store as it now
/// stands (a copy carried a holder renamed: `AccessOf::Named`), and
/// announces each change as a rename on one server does.
///
/// # Errors
/// The store's.
async fn rename_present(s: &crate::state::AppState, aid: &ArtifactId) -> Result<()> {
    let listed: Vec<(String, Option<String>)> = s
        .presence
        .for_artifact(aid.as_str())
        .into_iter()
        .map(|v| (v.public_id, v.display_name))
        .collect();
    if listed.is_empty() {
        return Ok(());
    }
    let renamed = s
        .store
        .call(move |st| {
            let mut out = Vec::new();
            for (pid, shown) in listed {
                if let Some(v) = st.viewer_by_public_id(&pid)?
                    && v.display_name != shown
                {
                    out.push((pid, v.display_name));
                }
            }
            Ok(out)
        })
        .await?;
    for (pid, name) in renamed {
        for a in s.presence.rename(&pid, name.as_deref()) {
            clax_realtime::presence::announce(&s.events, &s.presence, &a);
        }
    }
    Ok(())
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
/// its rows imported in order, then the live page set brought in step,
/// the names on its presence brought in step ([`rename_present`]), and the
/// server's own room sockets told to check again (`Access` naming the
/// artifact, and `SiteAccess` with whether its site is open to the world,
/// which closes visitors' sockets of a site closed).
///
/// A copy whose sequence is not greater than the last one taken
/// ([`SiteCopy::seq`]) changes nothing: `Ok(Some(taken))`, the last one
/// taken (it arrived late, or the instance's sequence fell behind, which
/// the instance learns from it). `Ok(None)` once taken in.
///
/// A server that holds no copy of the artifact takes as its first only a
/// copy that carries the artifact's own row: a copy of holders' rows alone
/// ([`admit_room`]'s, or a change of whose reading) is refused, imports
/// nothing, and is sent again.
///
/// # Errors
/// `invalid` for a first copy without the artifact's row; the store's.
pub async fn take_in(s: &crate::state::AppState, copy: SiteCopy) -> Result<Option<u64>> {
    let aid = ArtifactId::parse(&copy.artifact)
        .map_err(|_| CoreError::invalid("clax_rows", "not an artifact ID"))?;
    let id = aid.clone();
    let taken = s
        .store
        .call(move |st| {
            // A copy older than the last taken arrived late: a newer one,
            // or one the instance owes to overtake it, holds what it held.
            let last = st.clax_copy_taken()?;
            if copy.seq != 0 && copy.seq <= last {
                return Ok(Err(last));
            }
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
            if copy.seq != 0 {
                st.clax_copy_take(copy.seq)?;
            }
            Ok(Ok((st.live_origin(&id)?, st.site_open_to_world(&id)?)))
        })
        .await?;
    let (live, world) = match taken {
        Ok(t) => t,
        Err(last) => return Ok(Some(last)),
    };
    match live {
        Some(origin) => s.live_ids.insert(aid.as_str(), &origin),
        None => s.live_ids.remove(aid.as_str()),
    }
    rename_present(s, &aid).await?;
    s.events.publish(Event::Access {
        artifact_id: Some(aid.as_str().to_string()),
        of: Vec::new(),
    });
    s.events.publish(Event::SiteAccess {
        artifact_id: aid.as_str().to_string(),
        world,
    });
    Ok(None)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    /// A drafts copy crosses as it is: its files' bytes as they are (no
    /// base64), a draft whose files are not carried and the ended agents
    /// alike; anything cut short or with bytes no file names is refused.
    #[test]
    fn a_drafts_copy_crosses_with_its_bytes_as_they_are() {
        use clax_core::drafts::{DraftCopy, DraftFile};
        let file = |b: &[u8]| DraftFile::Bytes {
            bytes: b.into(),
            content_type: "text/html".into(),
        };
        let at: chrono::DateTime<chrono::Utc> = "2026-12-16T10:00:00Z".parse().unwrap();
        let copy = DraftsCopy {
            artifact: "7q3k9mzx2b4t".into(),
            whole: false,
            drafts: vec![
                DraftCopy {
                    agent: "a_1".into(),
                    harness: "claude".into(),
                    base_version: 2,
                    note: Some("n".into()),
                    token: "AAAAAAAAAAAAAAAAAAAAAA".into(),
                    updated_at: at,
                    files: Some(
                        [
                            ("index.html".to_string(), file(b"<p>\x00\xff raw</p>")),
                            ("gone.css".to_string(), DraftFile::Removed),
                            ("b.txt".to_string(), file(b"bee")),
                        ]
                        .into(),
                    ),
                    withheld: ["secret.css".to_string()].into(),
                },
                DraftCopy {
                    agent: "a_2".into(),
                    harness: "codex".into(),
                    base_version: 2,
                    note: None,
                    token: "BBBBBBBBBBBBBBBBBBBBBB".into(),
                    updated_at: at,
                    files: None,
                    withheld: BTreeSet::new(),
                },
            ],
            ended: vec!["a_3".into()],
        };
        let wire = copy.encode();
        let raw: &[u8] = b"<p>\x00\xff raw</p>";
        assert!(wire.windows(raw.len()).any(|w| w == raw), "raw bytes");
        assert_eq!(DraftsCopy::decode(&wire).unwrap(), copy);
        for cut in [0, 3, 10, wire.len() - 1] {
            assert!(DraftsCopy::decode(&wire[..cut]).is_err(), "{cut}");
        }
        let mut more = wire.clone();
        more.push(0);
        assert!(DraftsCopy::decode(&more).is_err());
    }

    fn due_of(events: &[Event]) -> Due {
        let mut due = Due::default();
        for e in events {
            SiteSync::hear(e, &mut due);
        }
        due
    }

    fn version(aid: &str, n: u32) -> Event {
        Event::Version {
            artifact_id: aid.into(),
            n,
            by_page: false,
            title: None,
            at: None,
        }
    }

    fn ns(b: &RelayBatch) -> Vec<u32> {
        b.events
            .iter()
            .map(|r| match r {
                Relayed::Version { n, .. } => *n,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn each_claxs_events_are_numbered_in_its_own_sequence_and_sent_in_order() {
        let (a, b) = ("abcdefghjkmn", "bcdefghjkmnp");
        let mut r = Relays::new("e1".into());
        r.hear(&version(a, 1));
        r.hear(&version(b, 1));
        r.hear(&version(a, 2));
        r.hear(&Event::Presence {
            artifact_id: a.into(),
            people: vec![],
        });
        assert_eq!(r.waiting(), [a, b]);
        let first = r.take(a).unwrap();
        assert_eq!(
            (first.epoch.as_str(), first.from, ns(&first)),
            ("e1", 1, vec![1, 2])
        );
        assert_eq!(r.take(b).unwrap().from, 1, "a sequence of its own");
        // A batch that was not sent goes back before what came since.
        r.hear(&version(a, 3));
        r.put_back(first);
        let again = r.take(a).unwrap();
        assert_eq!((again.from, ns(&again)), (1, vec![1, 2, 3]));
        r.hear(&version(a, 4));
        assert_eq!(r.take(a).unwrap().from, 4, "the sequence goes on");
        assert!(r.waiting().is_empty());
    }

    #[test]
    fn a_rebuilt_instance_goes_on_with_each_claxs_numbering_and_only_lost_events_make_a_gap() {
        let (a, b) = ("abcdefghjkmn", "bcdefghjkmnp");
        let marks: Arc<dyn RelayMarks> = Arc::new(MemoryRelayMarks::default());
        let mut order = RelayOrder::default();
        let send = |r: &mut Relays, order: &mut RelayOrder, n: u32| {
            r.hear(&version(a, n));
            r.keep();
            order.take(r.take(a).unwrap())
        };
        let mut r = Relays::with_marks("e1".into(), marks.clone());
        assert!(!send(&mut r, &mut order, 1).gap, "the first of all");
        // The instance's server built anew over the same storage (a wake):
        // an epoch of its own, the clax's numbering kept.
        let mut r = Relays::with_marks("e2".into(), marks.clone());
        let t = send(&mut r, &mut order, 2);
        assert_eq!((t.gap, t.events.len()), (false, 1), "a wake is no gap");
        // A batch lost on the way: the next one is a gap.
        r.hear(&version(a, 3));
        r.keep();
        let _lost = r.take(a).unwrap();
        assert!(send(&mut r, &mut order, 4).gap, "3 was lost");
        // Queued and never sent before a rebuild: lost with that server.
        r.hear(&version(a, 5));
        r.keep();
        let mut r = Relays::with_marks("e3".into(), marks.clone());
        assert!(
            send(&mut r, &mut order, 6).gap,
            "5 was lost with the server"
        );
        assert!(!send(&mut r, &mut order, 7).gap);
        // A clax first numbered by a rebuilt server starts at 1, with no gap.
        r.hear(&version(b, 1));
        r.keep();
        assert!(!RelayOrder::default().take(r.take(b).unwrap()).gap);
        // A receiver that fell behind: every clax's next batch is a gap.
        r.restart("e4".into());
        assert!(send(&mut r, &mut order, 8).gap);
        // And that numbering is the one a later rebuild goes on with.
        let mut r = Relays::with_marks("e5".into(), marks.clone());
        assert!(!send(&mut r, &mut order, 9).gap);
        // A deleted clax's numbering is forgotten.
        r.forget(a);
        assert_eq!(marks.load(a), None);
    }

    #[test]
    fn a_full_queue_drops_the_oldest_and_a_new_epoch_drops_the_rest() {
        let a = "abcdefghjkmn";
        let mut r = Relays::new("e1".into());
        for n in 1..=(RELAY_QUEUE as u32 + 3) {
            r.hear(&version(a, n));
        }
        let b = r.take(a).unwrap();
        assert_eq!(b.events.len(), RELAY_QUEUE);
        assert_eq!(b.from, 4, "the first three were dropped: a gap at the clax");
        // A batch of an epoch that ended is not put back.
        r.hear(&version(a, 1));
        r.restart("e2".into());
        r.put_back(b);
        assert!(r.waiting().is_empty());
        r.hear(&version(a, 9));
        let b = r.take(a).unwrap();
        assert_eq!((b.epoch.as_str(), b.from), ("e2", 1));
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
            Event::Drafts {
                artifact_id: "hjkmnpqrstvw".into(),
                drafts: Vec::new(),
            },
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
        assert_eq!(
            due.drafts.into_iter().collect::<Vec<_>>(),
            ["hjkmnpqrstvw"],
            "a draft's change sends its drafts, not its copy"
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
