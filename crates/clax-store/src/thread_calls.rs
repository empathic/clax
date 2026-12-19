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
pub(crate) fn thread_sides_in(c: &Connection, ids: &[String]) -> Result<HashMap<String, ThreadSide>> {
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
                    cm.via_harness = None;
                    cm.agent_person = None;
                    cm.agent = None;
                    if let Some(sid) = raw.via_session_id.as_deref() {
                        let mut stmt = c.prepare_cached(COMMENT_ACCOUNT)?;
                        let mut rows = stmt.query(params![sid])?;
                        if let Some(r) = rows.next()? {
                            cm.via_harness = r.get(0)?;
                            cm.agent_person = r.get(1)?;
                            cm.agent = crate::threads::comment_agent(
                                r.get(2)?,
                                r.get(1)?,
                                r.get(3)?,
                            );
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
                threads.push(t);
                sides.push(h.side);
            }
            Ok((threads, sides))
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
