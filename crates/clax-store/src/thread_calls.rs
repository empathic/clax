//! Typed calls on an artifact's threads held by a store of its own
//! ([`crate::thread_rows`]): what the instance asks that store for when a
//! request it decided (an agent's, by its credential) reads threads whose
//! rows moved there.
//!
//! The artifact's own store answers with its thread rows as they are
//! ([`HeldThread`]): each thread with its comments, the fields its rows
//! keep that a served view leaves out (who resolved it, each comment's
//! session and page authors) and what a view adds from its thread tables
//! alone ([`ThreadSide`]: addressing versions, batch sends, a pending
//! address, a live path, moves, the session it was sent to). It reads no
//! row about sessions, deliveries or remotes, which it does not hold.
//!
//! The instance then derives from its own rows what a single store's
//! reads join in ([`Store::take_held`]: each agent comment's harness,
//! agent and person from its session, a mirrored comment's remote author)
//! and renders the view with its own code
//! ([`Store::thread_extras_with`]: deliveries, the owner from the sent-to
//! session, display names, remote links), so the view equals the one a
//! single store gives of the same rows.
//!
//! Every call names one artifact: the store answers only for an artifact
//! whose threads it holds (`threads_held`), and refuses a thread of another
//! artifact as it refuses one that does not exist (`NotFound`).

use crate::Store;
use crate::batches::ThreadSend;
use crate::feedback::id_array;
use crate::threads::ThreadMove;
use clax_core::model::Thread;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A read of an artifact's threads at their own store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum ThreadCall {
    /// One thread of the artifact, as [`Store::get_thread`] reads it.
    Get { thread_id: String },
    /// A page of the artifact's threads, as [`Store::list_threads`] reads
    /// it.
    List {
        include_resolved: bool,
        cursor: Option<String>,
        limit: usize,
    },
    /// The thread pick `pick_id` made on the artifact, a live page, within
    /// [`crate::live::PICK_TTL`], when it still exists
    /// ([`Store::picked_on_page`]): one thread, or none.
    Picked { pick_id: String },
}

/// The answer to a [`ThreadCall`]: the threads read, in order, and the
/// cursor of the next page (a `List`'s; `None` on its last page and for a
/// `Get`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldThreads {
    pub threads: Vec<HeldThread>,
    pub next: Option<String>,
}

/// One thread as its own store holds it (see the module docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldThread {
    pub thread: Thread,
    /// `threads.resolved_by_person` (never served).
    pub resolved_by_person: Option<String>,
    /// `threads.queue_id` (never served).
    pub queue_id: Option<String>,
    /// Each of `thread.comments`, in order.
    pub comments: Vec<HeldComment>,
    pub side: ThreadSide,
}

/// What a comment's rows keep beyond its served fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeldComment {
    /// The session an agent comment came through.
    pub via_session_id: Option<String>,
    /// A page's comment's authors (`page_authors`).
    pub page_authors: Vec<String>,
}

/// What a thread view adds to a thread from its thread tables alone
/// ([`crate::thread_rows::THREAD_TABLES`]); the rest of
/// [`crate::threads::ThreadExtras`] is the instance's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadSide {
    /// `threads.target_session_id`: the session it was sent to, which owns
    /// it.
    pub target_session_id: Option<String>,
    pub addressed_in: Vec<u32>,
    pub sends: Vec<SendRow>,
    pub addressed_pending: Option<(String, String)>,
    pub live_path: Option<String>,
    pub moves: Vec<MoveRow>,
}

/// A [`ThreadSend`] with every field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SendRow {
    pub batch_id: String,
    pub size: u32,
    pub note: Option<String>,
    pub sent_by: String,
    pub sent_at: String,
    pub sender: Option<String>,
}

impl From<SendRow> for ThreadSend {
    fn from(s: SendRow) -> ThreadSend {
        ThreadSend {
            batch_id: s.batch_id,
            size: s.size,
            note: s.note,
            sent_by: s.sent_by,
            sent_at: s.sent_at,
            sender: s.sender,
        }
    }
}

/// A [`ThreadMove`] as its row keeps it (the mover's name is the
/// instance's to read).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveRow {
    pub from_artifact_id: String,
    pub from_url: String,
    pub to_artifact_id: String,
    pub to_url: String,
    pub moved_by: String,
    pub rule_id: Option<String>,
    pub kind: String,
    pub at: String,
}

impl From<MoveRow> for ThreadMove {
    fn from(m: MoveRow) -> ThreadMove {
        ThreadMove {
            from_artifact_id: m.from_artifact_id,
            from_url: m.from_url,
            to_artifact_id: m.to_artifact_id,
            to_url: m.to_url,
            moved_by: m.moved_by,
            moved_by_name: None,
            rule_id: m.rule_id,
            kind: m.kind,
            at: m.at,
        }
    }
}

/// The [`ThreadSide`] of each of `ids` from the thread tables in `c`.
pub(crate) fn thread_sides_in(
    c: &Connection,
    ids: &[String],
) -> Result<HashMap<String, ThreadSide>> {
    use crate::threads::{
        ADDRESSED_IN_MANY, LIVE_PATHS_OF_MANY, MOVES_OF_MANY, PENDING_OF_MANY, SENDS_OF_MANY,
    };
    let mut out: HashMap<String, ThreadSide> = ids
        .iter()
        .map(|id| (id.clone(), ThreadSide::default()))
        .collect();
    let arr = id_array(ids);
    let mut stmt =
        c.prepare_cached("SELECT t.id, t.target_session_id FROM json_each(?1) j CROSS JOIN threads t ON t.id = j.value")?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.target_session_id = r.get(1)?;
        }
    }
    drop(rows);
    let mut stmt = c.prepare_cached(LIVE_PATHS_OF_MANY)?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.live_path = r.get(1)?;
        }
    }
    drop(rows);
    let mut stmt = c.prepare_cached(MOVES_OF_MANY)?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.moves.push(MoveRow {
                from_artifact_id: r.get(1)?,
                from_url: r.get(2)?,
                to_artifact_id: r.get(3)?,
                to_url: r.get(4)?,
                moved_by: r.get(5)?,
                rule_id: r.get(6)?,
                at: r.get(7)?,
                kind: r.get(8)?,
            });
        }
    }
    drop(rows);
    let mut stmt = c.prepare_cached(ADDRESSED_IN_MANY)?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.addressed_in.push(r.get(1)?);
        }
    }
    drop(rows);
    let mut stmt = c.prepare_cached(SENDS_OF_MANY)?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.sends.push(SendRow {
                batch_id: r.get(1)?,
                size: r.get(2)?,
                note: r.get(3)?,
                sent_by: r.get(4)?,
                sent_at: r.get(5)?,
                sender: r.get(6)?,
            });
        }
    }
    drop(rows);
    let mut stmt = c.prepare_cached(PENDING_OF_MANY)?;
    let mut rows = stmt.query(params![arr])?;
    while let Some(r) = rows.next()? {
        if let Some(s) = out.get_mut(&r.get::<_, String>(0)?) {
            s.addressed_pending = Some((r.get(1)?, r.get(2)?));
        }
    }
    Ok(out)
}

/// `threads` as their own store holds them, read in `c`.
fn held_in(c: &Connection, threads: Vec<Thread>) -> Result<Vec<HeldThread>> {
    let ids: Vec<String> = threads.iter().map(|t| t.id.clone()).collect();
    let mut sides = thread_sides_in(c, &ids)?;
    let mut sessions: HashMap<String, Option<String>> = HashMap::new();
    let mut stmt = c.prepare_cached(
        "SELECT c.id, c.via_session_id FROM json_each(?1) j CROSS JOIN comments c ON c.thread_id = j.value",
    )?;
    let mut rows = stmt.query(params![id_array(&ids)])?;
    while let Some(r) = rows.next()? {
        sessions.insert(r.get(0)?, r.get(1)?);
    }
    drop(rows);
    Ok(threads
        .into_iter()
        .map(|t| HeldThread {
            resolved_by_person: t.resolved_by_person.clone(),
            queue_id: t.queue_id.clone(),
            comments: t
                .comments
                .iter()
                .map(|c| HeldComment {
                    via_session_id: sessions.get(&c.id).cloned().flatten(),
                    page_authors: c.page_authors.clone(),
                })
                .collect(),
            side: sides.remove(&t.id).unwrap_or_default(),
            thread: t,
        })
        .collect())
}

/// An agent comment's fields a single store joins in from its session
/// (`threads::COMMENT_SELECT`), and a mirrored comment's remote author.
const COMMENT_ACCOUNT: &str = "SELECT s.harness, s.person, s.name,
        CASE WHEN s.person IS NULL THEN (SELECT display_name FROM viewers WHERE owner = 1)
             ELSE (SELECT display_name FROM viewers WHERE public_id = s.person) END
     FROM sessions s WHERE s.id = ?1";

impl Store {
    /// At an artifact's own store, answers `call` on artifact `aid`'s
    /// threads (see the module docs).
    ///
    /// # Errors
    /// `NotFound` when this store does not hold the artifact's threads,
    /// for a thread that is not one of the artifact's, and as
    /// [`Store::list_threads`] for a list.
    pub fn serve_thread_call(&self, aid: &ArtifactId, call: &ThreadCall) -> Result<HeldThreads> {
        if !self.threads_held(aid)? {
            return Err(CoreError::NotFound);
        }
        let (threads, next) = match call {
            ThreadCall::Get { thread_id } => match self.get_thread(thread_id)? {
                Some(t) if t.artifact_id == aid.as_str() => (vec![t], None),
                _ => return Err(CoreError::NotFound),
            },
            ThreadCall::List {
                include_resolved,
                cursor,
                limit,
            } => self.list_threads(aid, *include_resolved, cursor.as_deref(), *limit)?,
            ThreadCall::Picked { pick_id } => match self.picked_on_page(aid, pick_id)? {
                Some(tid) => (self.get_thread(&tid)?.into_iter().collect(), None),
                None => (Vec::new(), None),
            },
        };
        let threads = self.with_read(|c| held_in(c, threads))?;
        Ok(HeldThreads { threads, next })
    }

    /// At the instance, `held` threads as a single store reads them: each
    /// agent comment's harness, person and agent from its session here, a
    /// mirrored comment's remote author, and the fields a served view
    /// leaves out; with each thread's [`ThreadSide`], in order, for
    /// [`Store::thread_extras_with`].
    ///
    /// # Errors
    /// The store's.
    pub fn take_held(&self, held: Vec<HeldThread>) -> Result<(Vec<Thread>, Vec<ThreadSide>)> {
        self.with_read(|c| {
            let mut threads = Vec::with_capacity(held.len());
            let mut sides = Vec::with_capacity(held.len());
            for h in held {
                let mut t = h.thread;
                t.resolved_by_person = h.resolved_by_person;
                t.queue_id = h.queue_id;
                for (cm, raw) in t.comments.iter_mut().zip(h.comments) {
                    cm.page_authors = raw.page_authors;
                    // An agent comment's session as its store kept it at the
                    // write, unless this store holds the session's row.
                    if let Some(sid) = raw.via_session_id.as_deref() {
                        let mut stmt = c.prepare_cached(COMMENT_ACCOUNT)?;
                        let mut rows = stmt.query(params![sid])?;
                        if let Some(r) = rows.next()? {
                            cm.via_harness = r.get(0)?;
                            cm.agent_person = r.get(1)?;
                            cm.agent =
                                crate::threads::comment_agent(r.get(2)?, r.get(1)?, r.get(3)?);
                        }
                    }
                    cm.remote_author = c
                        .prepare_cached(
                            "SELECT author_key FROM linked_comments WHERE comment_id = ?1",
                        )?
                        .query_row(params![cm.id], |r| r.get::<_, Option<String>>(0))
                        .optional()?
                        .flatten();
                }
                let mut side = h.side;
                // What this store decided of the thread's delivery, when its
                // threads moved from here, stands over what their own store
                // has heard of it so far (`thread.delivery`).
                let decided: Option<(bool, Option<String>)> = c
                    .prepare_cached(
                        "SELECT sent_to_agent, target_session_id FROM thread_summaries
                          WHERE thread_id = ?1 AND artifact_id = ?2",
                    )?
                    .query_row(params![t.id, t.artifact_id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if let Some((sent, target)) = decided {
                    t.sent_to_agent = sent;
                    side.target_session_id = target;
                    // Batch sends are this store's (`send_batches`).
                    let arr = serde_json::to_string(&[&t.id]).expect("strings serialise");
                    let mut stmt = c.prepare_cached(crate::threads::SENDS_OF_MANY)?;
                    let mut rows = stmt.query(params![arr])?;
                    side.sends.clear();
                    while let Some(r) = rows.next()? {
                        side.sends.push(SendRow {
                            batch_id: r.get(1)?,
                            size: r.get(2)?,
                            note: r.get(3)?,
                            sent_by: r.get(4)?,
                            sent_at: r.get(5)?,
                            sender: r.get(6)?,
                        });
                    }
                }
                threads.push(t);
                sides.push(side);
            }
            Ok((threads, sides))
        })
    }
}

/// The artifact's rows a thread write is checked against at the
/// artifact's own store: its row and, for a new thread, the version its
/// anchor names, as the caller's store holds them now (the instance's, or a
/// shell object's copy). The store puts them before the write, so the
/// write's own checks (the artifact live, its Comments switch, the
/// anchor's file) read what the caller reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WriteRows {
    pub artifact: crate::clax_rows::TableRows,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<crate::clax_rows::TableRows>,
}

/// One version's row, put beside the others ([`WriteRows::version`]).
const ONE_VERSION: crate::clax_rows::ClaxTable = crate::clax_rows::ClaxTable {
    name: "versions",
    rows: "artifact_id = ?1 AND n = ?2",
    take: crate::clax_rows::Take::Put,
    why: "the version a new thread's anchor names",
};

/// An agent session as a comment it wrote keeps it (`comments.session_*`):
/// what a store that holds the comment and not the session answers of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub id: String,
    pub harness: String,
    /// The session's person (`None`: the owner's agents).
    pub person: Option<String>,
    pub name: Option<String>,
    /// The person's display name, as the caller reads it.
    pub person_name: Option<String>,
}

/// An Idempotency-Key as a write carries it: the grant that sent it and
/// the key ([`crate::linked::CommentKey`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireKey {
    pub grant: String,
    pub key: String,
}

impl WireKey {
    fn as_key(&self) -> crate::linked::CommentKey<'_> {
        (self.grant.as_str(), self.key.as_str())
    }
}

/// A write of an artifact's threads at their own store, decided by its
/// caller (who may write, as whom, under which key); the store runs the
/// same write a single store runs ([`crate::threads`]), and what it
/// changes of the instance's rows goes in its outbox
/// ([`crate::thread_rows`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadWriteCall {
    pub ctx: clax_core::audit::AuditCtx,
    pub rows: WriteRows,
    pub write: ThreadWrite,
}

/// The writes of [`ThreadWriteCall`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "snake_case")]
pub enum ThreadWrite {
    /// A new thread ([`Store::create_thread_keyed_async`]); `clip` is the
    /// PNG's bytes, base64. On a live page, `pick` and `live_path` are
    /// [`Store::create_live_thread_async`]'s: a pick that made a thread
    /// already answers that thread ([`WriteDone::before`]), writing
    /// nothing; neither goes with `hidden` or `key`.
    Create {
        version_n: u32,
        anchor: Box<clax_core::Anchor>,
        author_name: String,
        author_public_id: Option<String>,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<String>,
        via_page: bool,
        #[serde(default)]
        hidden: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<WireKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        live_path: Option<String>,
    },
    /// A viewer's comment ([`Store::add_comment_keyed`]).
    Comment {
        thread_id: String,
        author_name: String,
        author_public_id: Option<String>,
        body: String,
        via_page: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<WireKey>,
    },
    /// An agent session's reply ([`Store::add_held_reply`]): `take`, the
    /// caller found the session takes the thread by it; `addressed`, the
    /// harness of a live page's pending address.
    Reply {
        thread_id: String,
        session: SessionSnapshot,
        body: String,
        take: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        addressed: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<WireKey>,
    },
    /// ClaxBot's reply as `author_name`, an agent's comment of no session
    /// ([`Store::add_comment_keyed`]), under `key`: the run's call, so a
    /// call made again finds the comment it made
    /// ([`crate::thread_seam::bot_key`]).
    BotReply {
        thread_id: String,
        author_name: String,
        body: String,
        key: WireKey,
    },
    /// A resolve by `by` ([`Store::resolve_thread_touched`]), or an agent's
    /// that also records its address ([`Store::resolve_thread_addressed`]:
    /// `agent` names its harness and whether the page is live).
    Resolve {
        thread_id: String,
        by: String,
        person: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<(String, bool)>,
    },
    /// [`Store::reopen_thread`].
    Reopen { thread_id: String },
    /// [`Store::delete_thread_touched_async`].
    Delete { thread_id: String },
}

/// What a [`ThreadWrite`] did: the thread as it is after it (`None` once
/// deleted), the comment it wrote, and, for a keyed write a key made
/// before, the thread and comment that write made ([`crate::linked::Keyed::Before`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WriteDone {
    pub thread: Option<HeldThread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<clax_core::model::Comment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<(String, String)>,
    /// The thread as it was before the write (a delete's, a resolve's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Thread>,
}

impl Store {
    /// The rows a write of artifact `aid`'s threads is checked against
    /// ([`WriteRows`]), with version `n`'s for a new thread, read here.
    ///
    /// # Errors
    /// `NotFound` for an artifact this store does not hold.
    pub fn write_rows(&self, aid: &ArtifactId, version: Option<u32>) -> Result<WriteRows> {
        self.with_read(|c| {
            let spec = crate::clax_rows::spec_of("artifacts")
                .ok_or_else(|| CoreError::invalid("clax_rows", "no spec of artifacts"))?;
            let artifact = crate::clax_rows::select(c, spec, Some(aid.as_str()), &[&aid.as_str()])?;
            if artifact.rows.is_empty() {
                return Err(CoreError::NotFound);
            }
            let version = match version {
                Some(n) => Some(crate::clax_rows::select(
                    c,
                    &ONE_VERSION,
                    Some(aid.as_str()),
                    &[&aid.as_str(), &n],
                )?),
                None => None,
            };
            Ok(WriteRows { artifact, version })
        })
    }

    /// At an artifact's own store, makes `call` on artifact `aid`'s
    /// threads (see [`ThreadWriteCall`]).
    ///
    /// # Errors
    /// `NotFound` when this store does not hold the artifact's threads or
    /// for a thread that is not one of them; the write's own.
    pub async fn serve_thread_write(
        &self,
        aid: &ArtifactId,
        call: ThreadWriteCall,
    ) -> Result<WriteDone> {
        if !self.threads_held(aid)? {
            return Err(CoreError::NotFound);
        }
        let ThreadWriteCall { ctx, rows, write } = call;
        self.with_tx(|tx| {
            let id = aid.as_str();
            for t in std::iter::once(&rows.artifact).chain(rows.version.as_ref()) {
                if t.key.as_deref() != Some(id) {
                    return Err(CoreError::invalid(
                        "clax_rows",
                        "the rows of another artifact",
                    ));
                }
            }
            if rows.artifact.table != "artifacts" {
                return Err(CoreError::invalid("clax_rows", "not the artifact's row"));
            }
            crate::clax_rows::take_in(tx, &rows.artifact)?;
            if let Some(v) = &rows.version {
                if v.table != "versions" {
                    return Err(CoreError::invalid("clax_rows", "not a version's row"));
                }
                crate::clax_rows::take_in_as(tx, v, &ONE_VERSION)?;
            }
            Ok(())
        })?;
        let mine = |tid: &str| -> Result<Thread> {
            match self.get_thread(tid)? {
                Some(t) if t.artifact_id == aid.as_str() => Ok(t),
                _ => Err(CoreError::NotFound),
            }
        };
        let held = |t: Thread| -> Result<HeldThread> {
            Ok(self
                .with_read(|c| held_in(c, vec![t]))?
                .pop()
                .expect("one thread held"))
        };
        let after = |tid: &str| -> Result<Option<HeldThread>> {
            match self.get_thread(tid)? {
                Some(t) => Ok(Some(held(t)?)),
                None => Ok(None),
            }
        };
        let mut done = WriteDone {
            thread: None,
            comment: None,
            before: None,
            was: None,
        };
        match write {
            ThreadWrite::Create {
                version_n,
                anchor,
                author_name,
                author_public_id,
                body,
                clip,
                via_page,
                hidden,
                key,
                pick,
                live_path,
            } => {
                use base64::Engine as _;
                let clip = match clip {
                    Some(b) => Some(
                        base64::engine::general_purpose::STANDARD
                            .decode(b)
                            .map_err(|_| {
                                CoreError::invalid("invalid_clip", "the clip is not base64")
                            })?,
                    ),
                    None => None,
                };
                let t = crate::threads::NewThread {
                    version_n,
                    anchor: *anchor,
                    author_name,
                    author_public_id,
                    body,
                    clip,
                    via_page,
                };
                let picked = |pick: &str| -> Result<Option<(String, String)>> {
                    let Some(tid) = self.picked_on_page(aid, pick)? else {
                        return Ok(None);
                    };
                    let first = self
                        .get_thread(&tid)?
                        .and_then(|t| t.comments.first().map(|c| c.id.clone()))
                        .unwrap_or_default();
                    Ok(Some((tid, first)))
                };
                if pick.is_some() || live_path.is_some() {
                    if !hidden.is_empty() || key.is_some() {
                        return Err(CoreError::invalid(
                            "invalid_args",
                            "a live page's thread is written with no hidden files and no key",
                        ));
                    }
                    if let Some(p) = &pick
                        && let Some((tid, cid)) = picked(p)?
                    {
                        done.thread = after(&tid)?;
                        done.before = Some((tid, cid));
                        return Ok(done);
                    }
                    match self
                        .create_live_thread_async(
                            &ctx,
                            aid,
                            t,
                            pick.as_deref(),
                            live_path.as_deref(),
                        )
                        .await?
                    {
                        Some(t) => done.thread = Some(held(t)?),
                        None => {
                            // The pick made a thread in a write that raced
                            // this one.
                            let p = pick.as_deref().unwrap_or_default();
                            let (tid, cid) = picked(p)?.ok_or(CoreError::NotFound)?;
                            done.thread = after(&tid)?;
                            done.before = Some((tid, cid));
                        }
                    }
                    return Ok(done);
                }
                match self
                    .create_thread_keyed_async(
                        &ctx,
                        aid,
                        t,
                        &hidden,
                        key.as_ref().map(WireKey::as_key),
                    )
                    .await?
                {
                    crate::linked::Keyed::Made(t) => done.thread = Some(held(t)?),
                    crate::linked::Keyed::Before {
                        thread_id,
                        comment_id,
                    } => {
                        done.thread = after(&thread_id)?;
                        done.before = Some((thread_id, comment_id));
                    }
                }
            }
            ThreadWrite::Comment {
                thread_id,
                author_name,
                author_public_id,
                body,
                via_page,
                key,
            } => {
                mine(&thread_id)?;
                let c = crate::threads::NewComment {
                    author_kind: crate::threads::AUTHOR_VIEWER,
                    author_name,
                    author_public_id,
                    via_session_id: None,
                    body,
                    via_page,
                };
                match self.add_comment_keyed(
                    &ctx,
                    &thread_id,
                    c,
                    key.as_ref().map(WireKey::as_key),
                )? {
                    crate::linked::Keyed::Made(c) => done.comment = Some(c),
                    crate::linked::Keyed::Before {
                        thread_id,
                        comment_id,
                    } => done.before = Some((thread_id, comment_id)),
                }
                done.thread = after(&thread_id)?;
            }
            ThreadWrite::BotReply {
                thread_id,
                author_name,
                body,
                key,
            } => {
                mine(&thread_id)?;
                let c = crate::threads::NewComment {
                    author_kind: crate::threads::AUTHOR_AGENT,
                    author_name,
                    author_public_id: None,
                    via_session_id: None,
                    body,
                    via_page: false,
                };
                match self.add_comment_keyed(&ctx, &thread_id, c, Some(key.as_key()))? {
                    crate::linked::Keyed::Made(c) => done.comment = Some(c),
                    crate::linked::Keyed::Before {
                        thread_id,
                        comment_id,
                    } => done.before = Some((thread_id, comment_id)),
                }
                done.thread = after(&thread_id)?;
            }
            ThreadWrite::Reply {
                thread_id,
                session,
                body,
                take,
                addressed,
                key,
            } => {
                mine(&thread_id)?;
                match self.add_held_reply(
                    &ctx,
                    aid,
                    &thread_id,
                    &session,
                    body,
                    take,
                    addressed.as_deref(),
                    key.as_ref().map(WireKey::as_key),
                )? {
                    crate::linked::Keyed::Made(c) => done.comment = Some(c),
                    crate::linked::Keyed::Before {
                        thread_id,
                        comment_id,
                    } => done.before = Some((thread_id, comment_id)),
                }
                done.thread = after(&thread_id)?;
            }
            ThreadWrite::Resolve {
                thread_id,
                by,
                person,
                agent,
            } => {
                done.was = Some(mine(&thread_id)?);
                match agent {
                    Some((harness, live)) => {
                        self.resolve_thread_addressed(
                            &ctx,
                            aid,
                            &thread_id,
                            &by,
                            &harness,
                            live,
                            person.as_deref(),
                        )?;
                    }
                    None => {
                        self.resolve_thread_by(&ctx, &thread_id, &by, person.as_deref())?;
                    }
                }
                done.thread = after(&thread_id)?;
            }
            ThreadWrite::Reopen { thread_id } => {
                mine(&thread_id)?;
                let t = self.reopen_thread(&ctx, &thread_id)?;
                done.thread = Some(held(t)?);
            }
            ThreadWrite::Delete { thread_id } => {
                mine(&thread_id)?;
                let (t, _) = self.delete_thread_touched_async(&ctx, &thread_id).await?;
                done.was = Some(t);
            }
        }
        Ok(done)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
