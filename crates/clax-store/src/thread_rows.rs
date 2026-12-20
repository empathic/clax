//! An artifact's threads held by a store of its own (on the Worker, the
//! database of the clax's shell object, which holds its threads and the
//! app host's side of it; the clax's artifact object, which serves its
//! site, holds none): the one-time move of its thread rows out of the
//! instance's store, and the outbox through which that store tells the
//! instance what each thread write changes of the instance's own rows. On
//! a local daemon the instance's store is every artifact's: nothing moves
//! and no outbox is written.
//!
//! # What moves
//!
//! [`THREAD_TABLES`] lists every table whose rows are reachable only
//! through a thread of the artifact, with why. Rows the instance keeps
//! for its own reasons and that name a thread (inbox items, audit
//! history, agents' feedback, approvals, questions, jobs, queues, remote
//! links, ClaxBot follow-ups) do not move: what a thread write changes of
//! them crosses through the outbox, or the move refuses
//! ([`move_refusal`]). Every other artifact's threads move: at their
//! first thread request at the instance and from the host's pass
//! (`clax_http::thread_host`).
//!
//! # The move
//!
//! At the instance, in order, each step its own transaction:
//!
//! 1. [`Store::begin_threads_move`] fences the artifact (`threads_moved`
//!    state `moving`): from then on a trigger on every table of
//!    [`THREAD_TABLES`] aborts any write of the artifact's rows at the
//!    instance with `threads_moved`, by whatever path it comes.
//! 2. [`Store::export_threads`] reads its rows in one snapshot (only while
//!    fenced, so the snapshot is final).
//! 3. The artifact's own store takes them in ([`Store::import_threads`]),
//!    replacing what it holds of them, and marks them held
//!    (`threads_held`).
//! 4. [`Store::forget_threads`] deletes them at the instance and marks the
//!    artifact `moved`, in one transaction.
//!
//! A stop between any two steps loses and duplicates nothing: the fence
//! stays, so the instance's rows cannot change, and the move resumes from
//! step 2 (an import of the same rows again equals one import). Once the
//! artifact's own store wrote a thread row (`threads_held.written`), it
//! refuses any import, so a late resend never overwrites its record; the
//! host answers that refusal as the import made
//! (`clax_http::thread_host::import_into`: the store holds this move's
//! rows and is ahead of them), so a move stopped after its import goes on
//! to its forget however the store was written meanwhile.
//!
//! A live page's threads move as any clax's. Re-filing one onto another
//! page whose threads another store holds carries that one thread between
//! the two stores, once ([`crate::thread_transfer`]), and the instance's
//! readers of a site's threads (`crate::site`, `crate::live`,
//! `crate::joined`) read a moved thread's summary where its row is gone.
//!
//! # The outbox
//!
//! In the artifact's own store, a thread write of a held artifact writes,
//! in its own transaction, an operation ([`ClaxOp`]) for each change it
//! makes of the instance's rows (`clax_outbox`): its audit records
//! (`audit`), a quickstart's stop (`quickstart.stop`), an agent reply's
//! inbox items (`inbox.reply`, with the people in the thread, which the
//! instance cannot read), a look's read marks (`inbox.look`), and the
//! summary of each thread it wrote ([`ThreadSummary`], `thread.summary`),
//! from which the instance answers attention and participants. The host sends
//! them in order ([`Store::clax_outbox`]) and drops what the instance took
//! ([`Store::clax_outbox_taken`]); the instance applies each once
//! ([`Store::apply_clax_ops`]), recording its ID (`clax_ops_applied`), so
//! an operation delivered twice changes nothing.

use crate::Store;
use crate::clax_rows::{ClaxRows, ClaxTable, Take, select, take_in_with};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// The tables an artifact's threads move with, in the order an import
/// takes them in (parents first; foreign keys are checked at its commit).
/// Each is the artifact's alone: every row is reached through one of its
/// threads (or names the artifact and holds only its threads), so the
/// instance needs none of it once the threads moved.
pub const THREAD_TABLES: &[ClaxTable] = &[
    ClaxTable {
        name: "viewers",
        rows: "id IN (SELECT vt.viewer_id FROM viewer_threads vt
                        JOIN threads t ON t.id = vt.thread_id WHERE t.artifact_id = ?1)",
        take: Take::Put,
        why: "the viewers whose looks at its threads move (viewer_threads references \
              viewers): put, never deleted, as a site copy's are",
    },
    ClaxTable {
        name: "threads",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "its threads: anchor, status, who resolved, the session it was sent to",
    },
    ClaxTable {
        name: "comments",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "every comment of its threads",
    },
    ClaxTable {
        name: "mentions",
        rows: "comment_id IN (SELECT c.id FROM comments c JOIN threads t ON t.id = c.thread_id
                               WHERE t.artifact_id = ?1)",
        take: Take::Replace,
        why: "who each of its comments mentions",
    },
    ClaxTable {
        name: "page_authors",
        rows: "kind = 'comment' AND id IN (SELECT c.id FROM comments c
                 JOIN threads t ON t.id = c.thread_id WHERE t.artifact_id = ?1)",
        take: Take::Replace,
        why: "the page's authors a page's comment carries (an asset's stay: assets are \
              site rows the instance copies)",
    },
    ClaxTable {
        name: "version_threads",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "which version addressed each of its threads",
    },
    ClaxTable {
        name: "viewer_threads",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "each viewer's last look at each of its threads (attention)",
    },
    ClaxTable {
        name: "thread_moves",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "where each of its threads came from",
    },
    ClaxTable {
        name: "comment_keys",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "the Idempotency-Keys its threads and comments were written under",
    },
    ClaxTable {
        name: "live_pending",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "a live page's threads an agent said its next snapshot addresses",
    },
    ClaxTable {
        name: "live_picks",
        rows: "thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
        take: Take::Replace,
        why: "the element picks a live page's threads were made from",
    },
];

/// The tables that name a thread or a comment and stay at the instance,
/// with why: rows the instance keeps for its own reasons. A move refuses
/// an artifact whose threads some of them reference ([`move_refusal`]),
/// and what a thread write changes of the others crosses through the
/// outbox.
pub const STAYS: &[(&str, &str)] = &[
    (
        "audit_events",
        "the instance's history; a clax's records arrive as `audit` operations",
    ),
    (
        "inbox_items",
        "each person's inbox, the instance's; a clax's writes reach it as `inbox.reply` \
         and `inbox.look` operations, and a publish's items read the threads' summaries",
    ),
    (
        "feedback",
        "an agent session's deliveries, the instance's: they read a moved thread's \
         summary and comment digests (thread_facts, comment_facts)",
    ),
    (
        "send_batches",
        "the batch sends to agents, the instance's: deliveries read them, and a held \
         read takes a moved thread's sends from here (Store::take_held)",
    ),
    (
        "batch_threads",
        "which threads each batch sent, the instance's, beside send_batches",
    ),
    (
        "comment_digests",
        "the instance's digests of a moved thread's comments, which its deliveries read: \
         written with the thread's summary",
    ),
    (
        "approvals",
        "an agent's approvals, the instance's: a move refuses threads they are scoped to",
    ),
    (
        "approval_requests",
        "an agent's approval requests: a move refuses threads they are scoped to",
    ),
    (
        "job_threads",
        "the instance's jobs, beside them: a job names a moved thread by its ID, \
         checked against the thread's facts (thread_facts), and a thread deleted at its \
         own store leaves its jobs (deleted_here)",
    ),
    (
        "bot_follow_ups",
        "ClaxBot's queue of follow-ups, the instance's: a run reads and writes a moved \
         thread through clax_store::thread_seam, and its follow-ups read its summary",
    ),
    (
        "linked_threads",
        "a local daemon's remote links: a hosted instance has no remotes \
         (routes/remotes.rs), and a daemon holds every clax's threads itself \
         (thread_host::LocalThreads), so no linked thread moves",
    ),
    (
        "linked_comments",
        "a local daemon's remote links, beside linked_threads",
    ),
    (
        "linked_outbox",
        "a local daemon's remote links, beside linked_threads",
    ),
    (
        "queue_claims",
        "a queue's reports, the instance's: a move refuses a queue's reports",
    ),
    (
        "queue_fix_tickets",
        "a queue's reports, the instance's: a move refuses a queue's reports",
    ),
    (
        "report_diagnostics",
        "a queue's reports, the instance's: a move refuses a queue's reports",
    ),
    (
        "report_fixes",
        "a queue's reports, the instance's: a move refuses a queue's reports",
    ),
    (
        "thread_summaries",
        "what the instance reads of a moved artifact's threads (ThreadSummary)",
    ),
    (
        "thread_summary_people",
        "what the instance reads of a moved artifact's threads (ThreadSummary)",
    ),
    (
        "thread_summary_sessions",
        "what the instance reads of a moved artifact's threads (ThreadSummary)",
    ),
    (
        "thread_summary_versions",
        "what the instance reads of a moved artifact's threads (ThreadSummary)",
    ),
    (
        "thread_summary_looks",
        "what the instance reads of a moved artifact's threads (ThreadSummary)",
    ),
    (
        "threads_inbound",
        "what the instance wrote of a moved artifact's threads, until their own store took it",
    ),
    (
        "thread_ops_applied",
        "at a clax's store, the instance's operations it applied",
    ),
    (
        "threads_dirty",
        "a held artifact's threads a write changed, until its transaction puts their summaries \
         in the outbox",
    ),
    (
        "questions",
        "an agent's questions, the instance's: a question names the thread it was asked in",
    ),
    (
        "thread_transfers",
        "at the instance, a re-filed thread crossing between two pages' stores \
         (crate::thread_transfer)",
    ),
    (
        "thread_parcels",
        "at the store a re-filed thread left, its rows until its new page's store took them \
         (crate::thread_transfer)",
    ),
];

/// How many threads one page of a move's summaries writes
/// ([`Store::summarise_moving`]).
pub const SUMMARY_PAGE: usize = 50;

/// An artifact's thread rows as one store hands them to another
/// ([`Store::export_threads`]), with the newest viewer fold
/// (`app_data_folds`) they reflect: the store that takes them applies
/// the folds after it ([`Store::fold_threads`]).
///
/// It carries the artifact's own row too (as a site copy does,
/// `crate::clax_rows::CLAX_TABLES`), which a store holding nothing else
/// of the artifact (the Worker's thread store of a clax) needs for the
/// threads' keys; a store that has the row takes it in place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadExport {
    pub rows: ClaxRows,
    pub fold_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<crate::clax_rows::TableRows>,
}

/// What a pass over every artifact owes ([`Store::threads_due`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadsDue {
    /// Artifacts whose move stopped part-way.
    pub resumes: Vec<ArtifactId>,
    /// Moved artifacts with operations queued for their own store.
    pub inbound: Vec<ArtifactId>,
    /// Artifacts whose threads have not moved.
    pub moves: Vec<ArtifactId>,
    /// Threads a re-filing left crossing between two stores
    /// ([`crate::thread_transfer`]).
    pub transfers: Vec<String>,
}

impl ThreadsDue {
    pub fn is_empty(&self) -> bool {
        self.resumes.is_empty()
            && self.inbound.is_empty()
            && self.moves.is_empty()
            && self.transfers.is_empty()
    }
}

/// Where an artifact's thread rows stand at the instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveState {
    /// Fenced, still held here: the move runs or resumes.
    Moving,
    /// Gone to its own store.
    Moved,
}

/// One operation of a clax's outbox: what a thread write changed of the
/// instance's rows, named by `op_id`, in the order `seq` of its store.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaxOp {
    pub seq: i64,
    pub op_id: String,
    pub kind: String,
    pub body: serde_json::Value,
    pub created_at: String,
}

/// An `audit` operation's body: one audit record as the instance's
/// history stores it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct AuditOp {
    at: String,
    kind: String,
    actor: String,
    artifact: Option<String>,
    artifact2: Option<String>,
    thread: Option<String>,
    session: Option<String>,
    question: Option<String>,
    call: Option<String>,
    origin: Option<String>,
    body: String,
}

/// What the instance keeps of one moved thread, to answer without its
/// rows what it answered from them: attention and participants
/// (`crate::attention`). The artifact's own store puts a thread's summary
/// in the outbox (`thread.summary`) in the transaction of each write that
/// changes it; the instance writes the summaries of an artifact's threads
/// as it forgets their rows ([`Store::forget_threads`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadSummary {
    pub thread_id: String,
    pub artifact_id: String,
    /// `open` or `resolved`.
    pub status: String,
    pub created_at: String,
    /// As `threads.resolved_by` (`viewer:<public ID>` for a viewer).
    pub resolved_by: Option<String>,
    /// The newest comment with no author public ID (an agent's).
    pub anon_at: Option<String>,
    /// Its anchor's quote.
    pub quote: Option<String>,
    /// Each person who wrote a comment or is mentioned in one.
    pub people: Vec<SummaryPerson>,
    /// Each session a comment came through, with its newest comment.
    pub sessions: Vec<(String, String)>,
    /// Each version that addressed the thread, with when and its place
    /// among the links made then (the link's row in its store).
    pub versions: Vec<(u32, String, i64)>,
    /// Each viewer's look, by viewer row ID.
    pub looks: Vec<(String, String)>,
    /// What the instance's deliveries read of the thread's own row
    /// (`thread_facts`).
    #[serde(default)]
    pub facts: SummaryFacts,
    /// Its comments as the instance's deliveries, approvals and inbox read
    /// them (`comment_digests`), oldest first.
    #[serde(default)]
    pub comments: Vec<CommentDigest>,
}

/// A comment of a moved thread as the instance reads it to deliver it, to
/// let it through an approval and to name it in the inbox
/// (`comment_digests`, read through `comment_facts`): no mentions, no
/// reactions, no session beyond the person of an agent's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentDigest {
    pub id: String,
    pub author_name: String,
    pub author_kind: String,
    pub author_public_id: Option<String>,
    pub body: String,
    pub created_at: String,
    pub via_page: bool,
    pub reporter_id: Option<String>,
    pub via_harness: Option<String>,
    pub page_authors: Vec<String>,
    pub agent_person: Option<String>,
}

/// The columns of a thread's row that the instance reads to deliver it
/// (`thread_summaries`' columns from `version_n` on). `sent_to_agent` and
/// `target_session_id` are the instance's to decide: a summary from the
/// artifact's own store sets them only for a thread the instance had no
/// summary of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SummaryFacts {
    pub version_n: u32,
    pub anchor_json: String,
    pub has_clip: bool,
    pub queue_id: Option<String>,
    pub live_path: Option<String>,
    pub sent_to_agent: bool,
    pub target_session_id: Option<String>,
    pub resolved_at: Option<String>,
    pub resolved_by_person: Option<String>,
}

/// One person of a [`ThreadSummary`]: their newest comment (`None`: they
/// wrote none) and whether a comment mentions them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SummaryPerson {
    pub public_id: String,
    pub wrote_at: Option<String>,
    pub mentioned: bool,
}

/// The summary of thread `tid` from its rows in `c` (`None`: no such
/// thread).
pub(crate) fn summary_in(c: &Connection, tid: &str) -> Result<Option<ThreadSummary>> {
    type Head = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        SummaryFacts,
    );
    let head: Option<Head> = c
        .prepare_cached(
            "SELECT artifact_id, status, created_at, resolved_by,
                    CASE WHEN json_valid(anchor_json) THEN json_extract(anchor_json, '$.quote') END,
                    version_n, anchor_json, has_clip, queue_id, live_path, sent_to_agent,
                    target_session_id, resolved_at, resolved_by_person
               FROM threads WHERE id = ?1",
        )?
        .query_row(params![tid], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                SummaryFacts {
                    version_n: r.get(5)?,
                    anchor_json: r.get(6)?,
                    has_clip: r.get(7)?,
                    queue_id: r.get(8)?,
                    live_path: r.get(9)?,
                    sent_to_agent: r.get(10)?,
                    target_session_id: r.get(11)?,
                    resolved_at: r.get(12)?,
                    resolved_by_person: r.get(13)?,
                },
            ))
        })
        .optional()?;
    let Some((artifact_id, status, created_at, resolved_by, quote, facts)) = head else {
        return Ok(None);
    };
    let anon_at: Option<String> = c
        .prepare_cached(
            "SELECT MAX(created_at) FROM comments WHERE thread_id = ?1 AND author_public_id IS NULL",
        )?
        .query_row(params![tid], |r| r.get(0))?;
    let people: Vec<SummaryPerson> = c
        .prepare_cached(
            "SELECT p, MAX(wrote), MAX(mentioned) FROM (
               SELECT author_public_id AS p, created_at AS wrote, 0 AS mentioned FROM comments
                WHERE thread_id = ?1 AND author_public_id IS NOT NULL
               UNION ALL
               SELECT m.public_id, NULL, 1 FROM comments c JOIN mentions m ON m.comment_id = c.id
                WHERE c.thread_id = ?1)
              GROUP BY p ORDER BY p",
        )?
        .query_map(params![tid], |r| {
            Ok(SummaryPerson {
                public_id: r.get(0)?,
                wrote_at: r.get(1)?,
                mentioned: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let pairs = |sql: &str| -> Result<Vec<(String, String)>> {
        Ok(c.prepare_cached(sql)?
            .query_map(params![tid], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    let sessions = pairs(
        "SELECT via_session_id, MAX(created_at) FROM comments
          WHERE thread_id = ?1 AND via_session_id IS NOT NULL GROUP BY 1 ORDER BY 1",
    )?;
    let looks =
        pairs("SELECT viewer_id, looked_at FROM viewer_threads WHERE thread_id = ?1 ORDER BY 1")?;
    let versions: Vec<(u32, String, i64)> = c
        .prepare_cached(
            "SELECT version_n, MAX(created_at), MAX(rowid) FROM version_threads WHERE thread_id = ?1
              GROUP BY 1 ORDER BY 1",
        )?
        .query_map(params![tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(ThreadSummary {
        thread_id: tid.to_string(),
        artifact_id,
        status,
        created_at,
        resolved_by,
        anon_at,
        quote,
        people,
        sessions,
        versions,
        looks,
        facts,
        comments: digests_in(c, tid)?,
    }))
}

/// The digests of thread `tid`'s comments in `c`'s own rows, oldest first.
fn digests_in(c: &Connection, tid: &str) -> Result<Vec<CommentDigest>> {
    Ok(c.prepare_cached(
        "SELECT c.id, c.author_name, c.author_kind, c.author_public_id, c.body, c.created_at,
                    c.via_page, c.reporter_id, CASE WHEN s.id IS NULL THEN c.session_harness ELSE s.harness END,
                    (SELECT json_group_array(pa.author) FROM page_authors pa
                      WHERE pa.kind = 'comment' AND pa.id = c.id),
                    CASE WHEN s.id IS NULL THEN c.session_person ELSE s.person END
               FROM comments c LEFT JOIN sessions s ON s.id = c.via_session_id
              WHERE c.thread_id = ?1 ORDER BY c.created_at, c.id",
    )?
    .query_map(params![tid], |r| {
        let authors: Option<String> = r.get(9)?;
        Ok(CommentDigest {
            id: r.get(0)?,
            author_name: r.get(1)?,
            author_kind: r.get(2)?,
            author_public_id: r.get(3)?,
            body: r.get(4)?,
            created_at: r.get(5)?,
            via_page: r.get(6)?,
            reporter_id: r.get(7)?,
            via_harness: r.get(8)?,
            page_authors: authors
                .and_then(|a| serde_json::from_str(&a).ok())
                .unwrap_or_default(),
            agent_person: r.get(10)?,
        })
    })?
    .collect::<rusqlite::Result<_>>()?)
}

/// Thread `tid` as the instance's deliveries read it: from its own rows
/// when it holds them ([`crate::threads::thread_in`]), else from its
/// summary and comment digests, for a thread that moved to its artifact's
/// own store (no reactions, no agent names). `None`: no such thread, or
/// its artifact is deleted.
pub(crate) fn facts_thread_in(
    c: &Connection,
    tid: &str,
) -> Result<Option<clax_core::model::Thread>> {
    if let Some(t) = crate::threads::thread_in(c, tid)? {
        return Ok(Some(t));
    }
    type Row = (
        String,
        u32,
        String,
        String,
        bool,
        bool,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Option<Row> = c
        .prepare_cached(
            "SELECT s.artifact_id, s.version_n, s.anchor_json, s.status, s.sent_to_agent, s.has_clip,
                    s.created_at, s.resolved_at, s.resolved_by, s.resolved_by_person, s.queue_id
               FROM thread_summaries s JOIN artifacts a ON a.id = s.artifact_id
              WHERE s.thread_id = ?1 AND a.deleted_at IS NULL",
        )?
        .query_row(params![tid], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
            ))
        })
        .optional()?;
    let Some((
        artifact_id,
        version_n,
        anchor_json,
        status,
        sent,
        has_clip,
        created_at,
        resolved_at,
        resolved_by,
        resolved_by_person,
        queue_id,
    )) = row
    else {
        return Ok(None);
    };
    let anchor = serde_json::from_str(&anchor_json).map_err(|_| CoreError::Corrupt {
        artifact_id: artifact_id.clone(),
        column: "anchor_json",
        version: Some(version_n),
    })?;
    let comments = c
        .prepare_cached(
            "SELECT id, author_kind, author_name, author_public_id, via_harness, via_page, body,
                    created_at, page_authors_json, agent_person
               FROM comment_digests WHERE thread_id = ?1 ORDER BY created_at, id",
        )?
        .query_map(params![tid], |r| {
            let authors: Option<String> = r.get(8)?;
            Ok(clax_core::model::Comment {
                id: r.get(0)?,
                thread_id: tid.to_string(),
                author_kind: r.get(1)?,
                author_name: r.get(2)?,
                author_public_id: r.get(3)?,
                via_harness: r.get(4)?,
                via_page: r.get(5)?,
                body: r.get(6)?,
                created_at: r.get(7)?,
                page_authors: authors
                    .and_then(|a| serde_json::from_str(&a).ok())
                    .unwrap_or_default(),
                agent_person: r.get(9)?,
                remote_author: None,
                agent: None,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(clax_core::model::Thread {
        id: tid.to_string(),
        artifact_id,
        version_n,
        anchor,
        status,
        sent_to_agent: sent,
        has_clip,
        created_at,
        resolved_at,
        resolved_by,
        comments,
        resolved_by_person,
        queue_id,
    }))
}

/// Sets what the instance decides of thread `tid`'s delivery, in `tx`:
/// `sent` (`Some(true)`: marked sent) and `target` (`Some(None)`: no
/// target), on its own row when it holds the thread, else on its summary,
/// which queues the change for the artifact's own store
/// (`thread_summaries_delivery`).
///
/// A thread whose artifact's threads are moving (`threads_moved` state
/// `moving`) is fenced, and the decision never waits on the move (a
/// session's end, a grant's revoke, the idle reaper's batch): the fence is
/// lifted for these statements alone (`threads_fence_lifted`, as a viewer
/// fold lifts it), so the move's export, summaries and forget read the
/// change, and the change is queued for the artifact's own store as
/// `thread.delivery` (`threads_inbound`), which may have taken the rows
/// in before it. The host hands it there once the move ended
/// ([`Store::threads_due`] lists no moving artifact's operations).
pub(crate) fn set_delivery_in(
    tx: &Connection,
    tid: &str,
    sent: Option<bool>,
    target: Option<Option<&str>>,
) -> Result<()> {
    let moving: Option<String> = tx
        .prepare_cached(
            "SELECT t.artifact_id FROM threads t
               JOIN threads_moved m ON m.artifact_id = t.artifact_id AND m.state = 'moving'
              WHERE t.id = ?1",
        )?
        .query_row(params![tid], |r| r.get(0))
        .optional()?;
    let lifted = moving.is_some()
        && tx.execute(
            "INSERT OR IGNORE INTO threads_fence_lifted (one) VALUES (1)",
            [],
        )? == 1;
    set_delivery_columns_in(tx, tid, sent, target)?;
    if lifted {
        tx.execute("DELETE FROM threads_fence_lifted", [])?;
    }
    let Some(aid) = moving else {
        return Ok(());
    };
    let (sent, target): (bool, Option<String>) = tx.query_row(
        "SELECT sent_to_agent, target_session_id FROM threads WHERE id = ?1",
        params![tid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let body = serde_json::json!({
        "thread_id": tid, "sent_to_agent": sent, "target_session_id": target,
    });
    tx.execute(
        "INSERT INTO threads_inbound (op_id, artifact_id, kind, body_json, created_at)
         VALUES (?1, ?2, 'thread.delivery', ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
        params![clax_core::ids::new_ulid(), aid, body.to_string()],
    )?;
    Ok(())
}

/// [`set_delivery_in`]'s writes of the columns, on the thread's row and on
/// its summary.
fn set_delivery_columns_in(
    tx: &Connection,
    tid: &str,
    sent: Option<bool>,
    target: Option<Option<&str>>,
) -> Result<()> {
    for (table, key) in [("threads", "id"), ("thread_summaries", "thread_id")] {
        if let Some(sent) = sent {
            tx.execute(
                &format!("UPDATE {table} SET sent_to_agent = ?2 WHERE {key} = ?1"),
                params![tid, sent],
            )?;
        }
        if let Some(target) = target {
            tx.execute(
                &format!("UPDATE {table} SET target_session_id = ?2 WHERE {key} = ?1"),
                params![tid, target],
            )?;
        }
    }
    Ok(())
}

/// Replaces the instance's summary of thread `tid` with `summary` (`None`:
/// the thread is gone), in `tx`. With `keep_delivery`, a summary the
/// instance had keeps its `sent_to_agent` and `target_session_id`
/// ([`SummaryFacts`]).
pub(crate) fn put_summary_in(
    tx: &Connection,
    tid: &str,
    summary: Option<&ThreadSummary>,
    keep_delivery: bool,
) -> Result<()> {
    let kept: Option<(bool, Option<String>)> = if keep_delivery {
        tx.prepare_cached(
            "SELECT sent_to_agent, target_session_id FROM thread_summaries WHERE thread_id = ?1",
        )?
        .query_row(params![tid], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
    } else {
        None
    };
    for table in [
        "thread_summary_people",
        "thread_summary_sessions",
        "thread_summary_versions",
        "thread_summary_looks",
        "comment_digests",
        "thread_summaries",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE thread_id = ?1"),
            params![tid],
        )?;
    }
    let Some(s) = summary else {
        return Ok(());
    };
    let f = &s.facts;
    let (sent, target) = kept.unwrap_or((f.sent_to_agent, f.target_session_id.clone()));
    tx.execute(
        "INSERT INTO thread_summaries
           (thread_id, artifact_id, status, created_at, resolved_by, anon_at, quote,
            version_n, anchor_json, has_clip, queue_id, live_path, sent_to_agent, target_session_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            s.thread_id,
            s.artifact_id,
            s.status,
            s.created_at,
            s.resolved_by,
            s.anon_at,
            s.quote,
            f.version_n,
            f.anchor_json,
            f.has_clip,
            f.queue_id,
            f.live_path,
            sent,
            target
        ],
    )?;
    tx.execute(
        "UPDATE thread_summaries SET resolved_at = ?2, resolved_by_person = ?3 WHERE thread_id = ?1",
        params![tid, f.resolved_at, f.resolved_by_person],
    )?;
    for d in &s.comments {
        tx.execute(
            "INSERT INTO comment_digests
               (id, thread_id, author_name, author_kind, author_public_id, body, created_at, via_page,
                reporter_id, via_harness, page_authors_json, agent_person)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                d.id,
                tid,
                d.author_name,
                d.author_kind,
                d.author_public_id,
                d.body,
                d.created_at,
                d.via_page,
                d.reporter_id,
                d.via_harness,
                serde_json::to_string(&d.page_authors).expect("strings serialise"),
                d.agent_person
            ],
        )?;
    }
    for p in &s.people {
        tx.execute(
            "INSERT INTO thread_summary_people (thread_id, public_id, wrote_at, mentioned)
             VALUES (?1, ?2, ?3, ?4)",
            params![tid, p.public_id, p.wrote_at, p.mentioned],
        )?;
    }
    for (sid, at) in &s.sessions {
        tx.execute(
            "INSERT INTO thread_summary_sessions (thread_id, session_id, at) VALUES (?1, ?2, ?3)",
            params![tid, sid, at],
        )?;
    }
    for (n, at, ord) in &s.versions {
        tx.execute(
            "INSERT INTO thread_summary_versions (thread_id, version_n, created_at, ord)
             VALUES (?1, ?2, ?3, ?4)",
            params![tid, n, at, ord],
        )?;
    }
    for (vid, at) in &s.looks {
        tx.execute(
            "INSERT INTO thread_summary_looks (viewer_id, thread_id, looked_at) VALUES (?1, ?2, ?3)",
            params![vid, tid, at],
        )?;
    }
    Ok(())
}

/// A viewer fold (public ID `old` into `new`, viewer rows `old_vid` into
/// `new_vid`) applied to the instance's thread summaries in `tx`: those
/// of thread `only`, or every one.
pub(crate) fn fold_summaries_in(
    tx: &Connection,
    only: Option<&str>,
    (old, old_vid): (&str, Option<&str>),
    (new, new_vid): (&str, Option<&str>),
) -> Result<()> {
    let which = "(?3 IS NULL OR thread_id = ?3)";
    tx.execute(
        &format!(
            "INSERT INTO thread_summary_people (thread_id, public_id, wrote_at, mentioned)
             SELECT thread_id, ?2, wrote_at, mentioned FROM thread_summary_people
              WHERE public_id = ?1 AND {which}
             ON CONFLICT (thread_id, public_id) DO UPDATE SET
               wrote_at = CASE WHEN wrote_at IS NULL THEN excluded.wrote_at
                               WHEN excluded.wrote_at IS NULL THEN wrote_at
                               ELSE MAX(wrote_at, excluded.wrote_at) END,
               mentioned = MAX(mentioned, excluded.mentioned)"
        ),
        params![old, new, only],
    )?;
    tx.execute(
        &format!("DELETE FROM thread_summary_people WHERE public_id = ?1 AND {which}"),
        params![old, new, only],
    )?;
    tx.execute(
        &format!(
            "UPDATE thread_summaries SET resolved_by = 'viewer:' || ?2
              WHERE resolved_by = 'viewer:' || ?1 AND {which}"
        ),
        params![old, new, only],
    )?;
    if let (Some(from), Some(into)) = (old_vid, new_vid) {
        tx.execute(
            &format!(
                "INSERT INTO thread_summary_looks (viewer_id, thread_id, looked_at)
                 SELECT ?2, thread_id, looked_at FROM thread_summary_looks
                  WHERE viewer_id = ?1 AND {which}
                 ON CONFLICT (viewer_id, thread_id) DO UPDATE SET
                   looked_at = MAX(looked_at, excluded.looked_at)"
            ),
            params![from, into, only],
        )?;
        tx.execute(
            &format!("DELETE FROM thread_summary_looks WHERE viewer_id = ?1 AND {which}"),
            params![from, into, only],
        )?;
    }
    Ok(())
}

/// Whether artifact `aid`'s threads moved, or are moving, from this
/// store (`threads_moved`), read in `c`: what the instance writes of
/// them then goes to their own store ([`Store::threads_inbound`]).
pub(crate) fn moved_in(c: &Connection, aid: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT EXISTS (SELECT 1 FROM threads_moved WHERE artifact_id = ?1)")?
            .query_row(params![aid], |r| r.get(0))?,
    )
}

/// Whether `tid` is a thread of artifact `aid` here, held or summarised.
pub(crate) fn thread_of_in(c: &Connection, aid: &str, tid: &str) -> Result<bool> {
    Ok(c
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM threads WHERE id = ?1 AND artifact_id = ?2)
                 OR EXISTS (SELECT 1 FROM thread_summaries WHERE thread_id = ?1 AND artifact_id = ?2)",
        )?
        .query_row(params![tid, aid], |r| r.get(0))?)
}

/// At the instance, links version `n` of moved artifact `aid` to its
/// thread `tid` (a link `source`, made `now`), in `tx`: in the thread's
/// summary at once, so what the instance reads shows it, and as a
/// `version.link` operation for the artifact's own store
/// (`threads_inbound`), which the host hands it before its next request
/// ([`Store::apply_thread_ops`] there). A link the summary has already is
/// made again by nothing. `pending`: the link settles the thread's pending
/// address there (a live page's snapshot, [`crate::live`]), whose source
/// it takes, `source` when the address is gone.
pub(crate) fn link_moved_in(
    tx: &Connection,
    aid: &str,
    n: u32,
    tid: &str,
    source: &str,
    now: &str,
    pending: bool,
) -> Result<()> {
    let made = tx.execute(
        "INSERT OR IGNORE INTO thread_summary_versions (thread_id, version_n, created_at, ord)
         SELECT ?1, ?2, ?3, COALESCE((SELECT MAX(ord) FROM thread_summary_versions), 0) + 1
          WHERE EXISTS (SELECT 1 FROM thread_summaries WHERE thread_id = ?1)",
        params![tid, n, now],
    )?;
    let summarised: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM thread_summaries WHERE thread_id = ?1)",
        params![tid],
        |r| r.get(0),
    )?;
    if summarised && made == 0 {
        return Ok(());
    }
    let mut body = serde_json::json!({
        "version_n": n, "thread_id": tid, "source": source, "at": now,
    });
    if pending {
        body["pending"] = serde_json::json!(true);
    }
    tx.execute(
        "INSERT INTO threads_inbound (op_id, artifact_id, kind, body_json, created_at)
         VALUES (?1, ?2, 'version.link', ?3, ?4)",
        params![clax_core::ids::new_ulid(), aid, body.to_string(), now],
    )?;
    Ok(())
}

/// At a store holding artifacts' threads, puts the summary of each thread
/// the transaction `tx` wrote (`threads_dirty`, which triggers mark) in
/// the outbox as `thread.summary`, with the newest viewer fold it
/// reflects, and clears the marks. Called by every write transaction
/// before it commits; a store holding no moved threads has no marks.
pub(crate) fn flush_summaries_in(tx: &Connection, now: &str) -> Result<()> {
    let dirty: Vec<(String, String)> = tx
        .prepare_cached("SELECT thread_id, artifact_id FROM threads_dirty ORDER BY thread_id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if dirty.is_empty() {
        return Ok(());
    }
    for (tid, aid) in &dirty {
        let fold_seq: i64 = tx
            .query_row(
                "SELECT fold_seq FROM threads_held WHERE artifact_id = ?1",
                params![aid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let body = serde_json::json!({
            "thread_id": tid,
            "fold_seq": fold_seq,
            "summary": summary_in(tx, tid)?,
        });
        outbox_put(tx, aid, "thread.summary", &body, now)?;
    }
    tx.execute("DELETE FROM threads_dirty", [])?;
    Ok(())
}

/// At the instance, the half of a resolve of moved thread `tid` of
/// artifact `aid` that is the instance's (`thread.resolve`): its
/// undelivered feedback rows go, and its open approval requests are
/// withdrawn, as a single store's resolve does
/// (`Store::resolve_thread_reason_in`).
pub(crate) fn resolved_here(
    st: &Store,
    tx: &rusqlite::Transaction<'_>,
    ctx: &clax_core::audit::AuditCtx,
    aid: &str,
    tid: &str,
    touched: &mut clax_core::feedback::Touched,
) -> Result<()> {
    let readers = crate::feedback::deliveries_in(tx, &[tid.to_string()], false)?
        .remove(tid)
        .map(|d| d.people())
        .unwrap_or_default();
    let deleted = tx.execute(
        "DELETE FROM feedback WHERE thread_id = ?1 AND delivered_at IS NULL",
        params![tid],
    )?;
    crate::approvals::withdraw_thread_in(st, tx, ctx, tid, "thread_resolved", &st.now())?;
    if deleted > 0 {
        touched.threads.insert((aid.to_string(), tid.to_string()));
        touched.withdrawn.insert(tid.to_string(), readers);
    }
    Ok(())
}

/// At the instance, the half of a delete of moved thread `tid` that is
/// the instance's (`thread.delete`): its feedback rows and ClaxBot
/// follow-ups go, its open approval requests are withdrawn, and the
/// sessions that held undelivered rows of it are told
/// (`Store::delete_thread_rows`).
pub(crate) fn deleted_here(
    st: &Store,
    tx: &rusqlite::Transaction<'_>,
    ctx: &clax_core::audit::AuditCtx,
    tid: &str,
    touched: &mut clax_core::feedback::Touched,
) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT DISTINCT target_session_id FROM feedback
         WHERE thread_id = ?1 AND delivered_at IS NULL AND target_session_id IS NOT NULL",
    )?;
    let targets = stmt
        .query_map(params![tid], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    touched.targets.extend(targets);
    tx.execute("DELETE FROM feedback WHERE thread_id = ?1", params![tid])?;
    tx.execute(
        "DELETE FROM batch_threads WHERE thread_id = ?1",
        params![tid],
    )?;
    st.thread_going_tx(tx, tid)?;
    tx.execute(
        "DELETE FROM bot_follow_ups WHERE thread_id = ?1",
        params![tid],
    )?;
    crate::approvals::withdraw_thread_in(st, tx, ctx, tid, "thread_deleted", &st.now())?;
    Ok(())
}

/// Refused: `invalid` with code `threads_not_movable`.
fn not_movable(msg: String) -> CoreError {
    CoreError::invalid("threads_not_movable", msg)
}

/// Why artifact `aid`'s threads cannot move, whatever the outbox carries:
/// rows the instance keeps that reference them by a foreign key or a
/// cascade, or that only the instance can serve (`None`: none). A live
/// page's threads move: a re-filing carries a thread between two pages'
/// stores ([`crate::thread_transfer`]), and the instance reads the sites'
/// threads through their summaries too (`thread_facts`).
pub(crate) fn move_refusal(c: &Connection, aid: &str) -> Result<Option<String>> {
    let checks: &[(&str, &str)] = &[
        // Not a clax: a deployer's record, whose content Clax never
        // stores, where a queue's reports are filed (crate::external,
        // crate::queues); its threads are the instance's.
        (
            "an external artifact's (its threads are a queue's reports, the instance's)",
            "SELECT EXISTS (SELECT 1 FROM external_artifacts WHERE artifact_id = ?1)
                 OR EXISTS (SELECT 1 FROM threads WHERE artifact_id = ?1 AND queue_id IS NOT NULL)",
        ),
    ];
    let mut why = Vec::new();
    for (what, sql) in checks {
        let has: bool = c.query_row(sql, params![aid], |r| r.get(0))?;
        if has {
            why.push(*what);
        }
    }
    Ok((!why.is_empty()).then(|| why.join(", ")))
}

/// At the instance, takes in thread `tid`'s summary from artifact `aid`'s
/// own store (`None`: the thread is gone there), in `tx`, keeping the
/// instance's delivery of it, then folds into it the viewer folds the
/// instance made after `fold_seq`, the newest the store had applied.
///
/// # Errors
/// `clax_op` for a summary of another artifact's thread; the store's.
pub(crate) fn apply_summary_in(
    tx: &Connection,
    aid: &str,
    tid: &str,
    fold_seq: i64,
    summary: Option<&ThreadSummary>,
) -> Result<()> {
    let theirs: Option<String> = tx
        .query_row(
            "SELECT artifact_id FROM thread_summaries WHERE thread_id = ?1
             UNION ALL SELECT artifact_id FROM threads WHERE id = ?1",
            params![tid],
            |r| r.get(0),
        )
        .optional()?;
    let ours = |a: &str| a == aid;
    // A thread re-filed onto this artifact's page, which its store took in
    // before the instance marked it arrived (crate::thread_transfer), is
    // this artifact's.
    let crossing = crate::thread_transfer::crossing_to_in(tx, tid, aid)?;
    if theirs.as_deref().is_some_and(|a| !ours(a) && !crossing)
        || summary.is_some_and(|s| !ours(&s.artifact_id) || s.thread_id != tid)
    {
        return Err(CoreError::invalid(
            "clax_op",
            "a summary of another artifact's thread",
        ));
    }
    put_summary_in(tx, tid, summary, true)?;
    // Folds the instance made after those the clax applied.
    let folds: Vec<(String, String, Option<String>, Option<String>)> = tx
        .prepare_cached(
            "SELECT old, new, old_viewer_id, new_viewer_id FROM app_data_folds
              WHERE seq > ?1 ORDER BY seq",
        )?
        .query_map(params![fold_seq], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (old, new, old_vid, new_vid) in &folds {
        fold_summaries_in(
            tx,
            Some(tid),
            (old, old_vid.as_deref()),
            (new, new_vid.as_deref()),
        )?;
    }
    Ok(())
}

/// Whether this store holds artifact `aid`'s threads as their own store
/// (`threads_held`), read in `c`.
pub(crate) fn held_in(c: &Connection, aid: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM threads_held WHERE artifact_id = ?1)",
        params![aid],
        |r| r.get(0),
    )?)
}

/// Adds an operation of `kind` with `body` to the outbox for artifact
/// `aid`, in the thread write's transaction `tx`, and marks the artifact's
/// threads written here.
pub(crate) fn outbox_put(
    tx: &Connection,
    aid: &str,
    kind: &str,
    body: &serde_json::Value,
    now: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO clax_outbox (op_id, artifact_id, kind, body_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![clax_core::ids::new_ulid(), aid, kind, body.to_string(), now],
    )?;
    tx.execute(
        "UPDATE threads_held SET written = 1 WHERE artifact_id = ?1",
        params![aid],
    )?;
    Ok(())
}

/// When artifact `aid`'s threads are held here, puts an audit record
/// about them in the outbox instead of this store's history, and answers
/// `true`. A record is about them when it names a thread or is of a
/// thread or comment kind.
#[allow(clippy::too_many_arguments)]
pub(crate) fn audit_to_outbox(
    tx: &Connection,
    at: &str,
    kind: &str,
    actor: &str,
    ids: &clax_core::audit::AuditIds,
    body: &str,
) -> Result<bool> {
    let Some(aid) = ids.artifact.as_deref() else {
        return Ok(false);
    };
    let about = ids.thread.is_some() || kind.starts_with("thread.") || kind.starts_with("comment.");
    if !about || !held_in(tx, aid)? {
        return Ok(false);
    }
    let op = AuditOp {
        at: at.to_string(),
        kind: kind.to_string(),
        actor: actor.to_string(),
        artifact: ids.artifact.clone(),
        artifact2: ids.artifact2.clone(),
        thread: ids.thread.clone(),
        session: ids.session.clone(),
        question: ids.question.clone(),
        call: ids.call.clone(),
        origin: ids.origin.clone(),
        body: body.to_string(),
    };
    let body = serde_json::to_value(&op).expect("serialisable audit operation");
    outbox_put(tx, aid, "audit", &body, at)?;
    Ok(true)
}

/// Fold `f` applied to artifact `aid`'s thread rows in `tx`: the
/// statements of `crate::viewers::fold` and `fold_authorship` on the
/// tables of [`THREAD_TABLES`], limited to the artifact's rows.
fn fold_thread_rows_in(
    tx: &rusqlite::Transaction<'_>,
    aid: &str,
    f: &crate::app_data::Fold,
    now: &str,
) -> Result<()> {
    let (old, new) = (f.old.as_str(), f.new.as_str());
    let token = if f.into_owner {
        clax_core::visibility::OWNER
    } else {
        new
    };
    let of_threads = "SELECT id FROM threads WHERE artifact_id = ?3";
    tx.execute(
        &format!(
            "UPDATE comments SET author_public_id = ?2
              WHERE author_public_id = ?1 AND thread_id IN ({of_threads})"
        ),
        params![old, new, aid],
    )?;
    let of_comments = "SELECT c.id FROM comments c JOIN threads t ON t.id = c.thread_id
                        WHERE t.artifact_id = ?3";
    tx.execute(
        &format!(
            "UPDATE OR IGNORE mentions SET public_id = ?2
              WHERE public_id = ?1 AND comment_id IN ({of_comments})"
        ),
        params![old, new, aid],
    )?;
    tx.execute(
        &format!("DELETE FROM mentions WHERE public_id = ?1 AND comment_id IN ({of_comments})"),
        params![old, aid, aid],
    )?;
    tx.execute(
        "UPDATE threads SET resolved_by = 'viewer:' || ?2
          WHERE resolved_by = 'viewer:' || ?1 AND artifact_id = ?3",
        params![old, new, aid],
    )?;
    tx.execute(
        "UPDATE threads SET resolved_by_person = ?2 WHERE resolved_by_person = ?1 AND artifact_id = ?3",
        params![old, token, aid],
    )?;
    tx.execute(
        "UPDATE send_batches SET sender = ?2 WHERE sender = ?1 AND artifact_id = ?3",
        params![old, token, aid],
    )?;
    tx.execute(
        &format!(
            "UPDATE OR IGNORE page_authors SET author = ?2
              WHERE author = ?1 AND kind = 'comment' AND id IN ({of_comments})"
        ),
        params![old, token, aid],
    )?;
    tx.execute(
        &format!(
            "DELETE FROM page_authors WHERE author = ?1 AND kind = 'comment' AND id IN ({of_comments})"
        ),
        params![old, aid, aid],
    )?;
    if let (Some(from), Some(into)) = (f.old_viewer_id.as_deref(), f.new_viewer_id.as_deref()) {
        tx.execute(
            "INSERT OR IGNORE INTO viewers (id, public_id, created_at) VALUES (?1, ?2, ?3)",
            params![into, new, now],
        )?;
        tx.execute(
            &format!(
                "INSERT INTO viewer_threads (viewer_id, thread_id, looked_at)
                 SELECT ?2, thread_id, looked_at FROM viewer_threads
                  WHERE viewer_id = ?1 AND thread_id IN ({of_threads})
                 ON CONFLICT (viewer_id, thread_id) DO UPDATE SET
                   looked_at = MAX(looked_at, excluded.looked_at)"
            ),
            params![from, into, aid],
        )?;
        tx.execute(
            &format!(
                "DELETE FROM viewer_threads WHERE viewer_id = ?1 AND thread_id IN ({of_threads})"
            ),
            params![from, into, aid],
        )?;
    }
    Ok(())
}

/// The oldest `limit` operations of artifact `aid` in `table` (the
/// outbox or the inbound queue), in order.
fn ops_of(c: &Connection, table: &str, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
    let rows: Vec<(i64, String, String, String, String)> = c
        .prepare_cached(&format!(
            "SELECT seq, op_id, kind, body_json, created_at FROM {table}
              WHERE artifact_id = ?1 ORDER BY seq LIMIT ?2"
        ))?
        .query_map(params![aid.as_str(), limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    rows.into_iter()
        .map(|(seq, op_id, kind, body, created_at)| {
            let body = serde_json::from_str(&body).map_err(|_| CoreError::Corrupt {
                artifact_id: aid.as_str().to_string(),
                column: "body_json",
                version: None,
            })?;
            Ok(ClaxOp {
                seq,
                op_id,
                kind,
                body,
                created_at,
            })
        })
        .collect()
}

/// The rows of artifact `aid`'s threads ([`THREAD_TABLES`]) in `c`.
fn select_threads(c: &Connection, aid: &str) -> Result<ClaxRows> {
    let tables = THREAD_TABLES
        .iter()
        .map(|t| select(c, t, Some(aid), &[&aid]))
        .collect::<Result<_>>()?;
    Ok(ClaxRows { tables })
}

impl Store {
    /// Where artifact `aid`'s thread rows stand at this store (`None`:
    /// here, and not moving).
    pub fn threads_move_state(&self, aid: &ArtifactId) -> Result<Option<MoveState>> {
        self.with_read(|c| {
            let state: Option<String> = c
                .query_row(
                    "SELECT state FROM threads_moved WHERE artifact_id = ?1",
                    params![aid.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(state.map(|s| match s.as_str() {
                "moved" => MoveState::Moved,
                _ => MoveState::Moving,
            }))
        })
    }

    /// What a pass over every artifact owes, up to `limit` of each kind
    /// ([`ThreadsDue`]): the moves that stopped, the moved artifacts with
    /// queued operations, the threads crossing between two stores, and
    /// the artifacts not deleted whose threads have not moved, in ID order
    /// after `after`.
    pub fn threads_due(&self, after: Option<&str>, limit: usize) -> Result<ThreadsDue> {
        self.with_read(|c| {
            let ids = |sql: &str, binds: &[&dyn rusqlite::ToSql]| -> Result<Vec<ArtifactId>> {
                let raw: Vec<String> = c
                    .prepare(sql)?
                    .query_map(binds, |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(raw
                    .iter()
                    .filter_map(|a| ArtifactId::parse(a).ok())
                    .collect())
            };
            let limit = limit as i64;
            let resumes = ids(
                "SELECT artifact_id FROM threads_moved WHERE state <> 'moved'
                  ORDER BY artifact_id LIMIT ?1",
                &[&limit],
            )?;
            // A moving artifact's operations wait for its move to end: an
            // import made after a hand would replace what the hand applied.
            let inbound = ids(
                "SELECT DISTINCT artifact_id FROM threads_inbound
                  WHERE artifact_id IN (SELECT artifact_id FROM threads_moved WHERE state = 'moved')
                  ORDER BY artifact_id LIMIT ?1",
                &[&limit],
            )?;
            let moves = ids(
                "SELECT id FROM artifacts
                  WHERE deleted_at IS NULL AND id > ?1
                    AND id NOT IN (SELECT artifact_id FROM threads_moved)
                  ORDER BY id LIMIT ?2",
                &[&after.unwrap_or(""), &limit],
            )?;
            let transfers: Vec<String> = c
                .prepare(
                    "SELECT thread_id FROM thread_transfers ORDER BY created_at, thread_id LIMIT ?1",
                )?
                .query_map(params![limit], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(ThreadsDue {
                resumes,
                inbound,
                moves,
                transfers,
            })
        })
    }

    /// Starts (or resumes) moving artifact `aid`'s threads to its own
    /// store: fences them here ([module docs](self), step 1).
    ///
    /// # Errors
    /// `threads_not_movable` for an artifact [`move_refusal`] names a
    /// reason for: nothing is fenced and its threads stay here. `NotFound`
    /// for an artifact this store does not hold.
    pub fn begin_threads_move(&self, aid: &ArtifactId) -> Result<MoveState> {
        let now = self.now();
        self.with_tx(|tx| {
            let id = aid.as_str();
            let held: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1)",
                params![id],
                |r| r.get(0),
            )?;
            if !held {
                return Err(CoreError::NotFound);
            }
            let state: Option<String> = tx
                .query_row(
                    "SELECT state FROM threads_moved WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            match state.as_deref() {
                Some("moved") => return Ok(MoveState::Moved),
                Some(_) => return Ok(MoveState::Moving),
                None => {}
            }
            if let Some(why) = move_refusal(tx, id)? {
                return Err(not_movable(format!("its threads have {why}")));
            }
            tx.execute(
                "INSERT INTO threads_moved (artifact_id, state, at) VALUES (?1, 'moving', ?2)",
                params![id, now],
            )?;
            Ok(MoveState::Moving)
        })
    }

    /// Artifact `aid`'s thread rows ([`THREAD_TABLES`]), read in one
    /// snapshot while they are fenced ([module docs](self), step 2).
    ///
    /// # Errors
    /// `threads_not_moving` (invalid) unless the artifact is fenced and
    /// its rows still here.
    pub fn export_threads(&self, aid: &ArtifactId) -> Result<ThreadExport> {
        self.with_read(|c| {
            let state: Option<String> = c
                .query_row(
                    "SELECT state FROM threads_moved WHERE artifact_id = ?1",
                    params![aid.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            if state.as_deref() != Some("moving") {
                return Err(CoreError::invalid(
                    "threads_not_moving",
                    "an artifact's threads are exported only while they move",
                ));
            }
            let fold_seq: i64 = c.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM app_data_folds",
                [],
                |r| r.get(0),
            )?;
            let spec = crate::clax_rows::spec_of("artifacts")
                .ok_or_else(|| CoreError::invalid("clax_rows", "no spec of artifacts"))?;
            Ok(ThreadExport {
                rows: select_threads(c, aid.as_str())?,
                fold_seq,
                artifact: Some(select(c, spec, Some(aid.as_str()), &[&aid.as_str()])?),
            })
        })
    }

    /// Takes artifact `aid`'s thread rows `export` in as their own store,
    /// replacing what it holds of them, and marks them held, with the
    /// newest viewer fold they reflect, in one
    /// transaction ([module docs](self), step 3). The artifact's own row
    /// must be here already (its site copy).
    ///
    /// # Errors
    /// `threads_written` (invalid) once this store wrote any of the
    /// artifact's threads, and nothing is taken in; `clax_rows` for a
    /// table [`THREAD_TABLES`] lacks; the database's (a row whose parent
    /// is missing fails at commit).
    pub fn import_threads(&self, aid: &ArtifactId, export: &ThreadExport) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            let id = aid.as_str();
            let written: Option<bool> = tx
                .query_row(
                    "SELECT written FROM threads_held WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            if written == Some(true) {
                return Err(CoreError::invalid(
                    "threads_written",
                    "this store wrote the artifact's threads since it took them in",
                ));
            }
            tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
            if let Some(row) = &export.artifact {
                if row.table != "artifacts" || row.key.as_deref().is_some_and(|k| k != id) {
                    return Err(CoreError::invalid(
                        "clax_rows",
                        "the row of another artifact",
                    ));
                }
                crate::clax_rows::take_in(tx, row)?;
            }
            for t in &export.rows.tables {
                if t.key.as_deref().is_some_and(|k| k != id) {
                    return Err(CoreError::invalid(
                        "clax_rows",
                        "rows of another artifact's threads",
                    ));
                }
                take_in_with(tx, t, THREAD_TABLES)?;
            }
            tx.execute(
                "INSERT INTO threads_held (artifact_id, imported_at, fold_seq) VALUES (?1, ?2, ?3)
                 ON CONFLICT (artifact_id) DO UPDATE SET imported_at = excluded.imported_at,
                   fold_seq = excluded.fold_seq",
                params![id, now, export.fold_seq],
            )?;
            // The instance writes these threads' summaries as it forgets
            // their rows: an import again is no write of them.
            tx.execute(
                "DELETE FROM threads_dirty WHERE artifact_id = ?1",
                params![id],
            )?;
            Ok(())
        })
    }

    /// Deletes artifact `aid`'s thread rows here and marks it moved, in one
    /// transaction, once its own store holds them ([module docs](self),
    /// step 4). An artifact moved already is left as it is.
    ///
    /// # Errors
    /// `threads_not_moving` (invalid) for an artifact not fenced.
    pub fn forget_threads(&self, aid: &ArtifactId) -> Result<()> {
        while !self.summarise_moving(aid, SUMMARY_PAGE)? {}
        let now = self.now();
        self.with_tx(|tx| {
            let id = aid.as_str();
            let state: Option<String> = tx
                .query_row(
                    "SELECT state FROM threads_moved WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?;
            match state.as_deref() {
                Some("moved") => return Ok(()),
                Some(_) => {}
                None => {
                    return Err(CoreError::invalid(
                        "threads_not_moving",
                        "an artifact's threads are forgotten only once they moved",
                    ));
                }
            }
            tx.execute(
                "UPDATE threads_moved SET state = 'forgetting' WHERE artifact_id = ?1",
                params![id],
            )?;
            // What the instance reads of them from now on.
            let tids: Vec<String> = tx
                .prepare("SELECT id FROM threads WHERE artifact_id = ?1")?
                .query_map(params![id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for tid in &tids {
                let summarised: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM thread_summaries WHERE thread_id = ?1)",
                    params![tid],
                    |r| r.get(0),
                )?;
                if !summarised {
                    put_summary_in(tx, tid, summary_in(tx, tid)?.as_ref(), false)?;
                }
            }
            // Children first; `viewers` rows are the instance's own.
            for t in THREAD_TABLES
                .iter()
                .rev()
                .filter(|t| t.take == Take::Replace)
            {
                tx.execute(
                    &format!("DELETE FROM \"{}\" WHERE {}", t.name, t.rows),
                    params![id],
                )?;
            }
            tx.execute(
                "UPDATE threads_moved SET state = 'moved', at = ?2 WHERE artifact_id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
    }

    /// One page of a move's summaries: the summaries of up to `page` of
    /// moving artifact `aid`'s threads after the last one a page wrote
    /// (`threads_moved.summary_cursor`), in one transaction; `true` once
    /// none is left (and for an artifact not moving: nothing to write).
    /// The artifact is fenced while it moves, so a summary written is
    /// final; a stop between pages resumes after the last.
    ///
    /// # Errors
    /// The store's.
    pub fn summarise_moving(&self, aid: &ArtifactId, page: usize) -> Result<bool> {
        self.with_tx(|tx| {
            let id = aid.as_str();
            let state: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT state, summary_cursor FROM threads_moved WHERE artifact_id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((state, cursor)) = state else {
                return Ok(true);
            };
            if state == "moved" {
                return Ok(true);
            }
            let tids: Vec<String> = tx
                .prepare(
                    "SELECT id FROM threads WHERE artifact_id = ?1 AND id > COALESCE(?2, '')
                      ORDER BY id LIMIT ?3",
                )?
                .query_map(params![id, cursor, page as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for tid in &tids {
                put_summary_in(tx, tid, summary_in(tx, tid)?.as_ref(), false)?;
            }
            if let Some(last) = tids.last() {
                tx.execute(
                    "UPDATE threads_moved SET summary_cursor = ?2 WHERE artifact_id = ?1",
                    params![id, last],
                )?;
            }
            Ok(tids.len() < page)
        })
    }

    /// The artifact thread `tid` belongs to as this store knows it: by its
    /// rows here, or by its summary once its artifact's threads moved
    /// (`None`: neither).
    pub fn artifact_of_thread(&self, tid: &str) -> Result<Option<ArtifactId>> {
        self.with_read(|c| {
            let aid: Option<String> = c
                .prepare_cached(
                    "SELECT artifact_id FROM threads WHERE id = ?1
                     UNION ALL SELECT artifact_id FROM thread_summaries WHERE thread_id = ?1
                     LIMIT 1",
                )?
                .query_row(params![tid], |r| r.get(0))
                .optional()?;
            aid.map(|a| ArtifactId::parse(&a)).transpose()
        })
    }

    /// Whether this store holds artifact `aid`'s threads as their own
    /// store.
    pub fn threads_held(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| held_in(c, aid.as_str()))
    }

    /// The newest viewer fold in the log (`app_data_folds`; 0 for none).
    pub fn fold_newest(&self) -> Result<i64> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM app_data_folds",
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// The newest viewer fold artifact `aid`'s threads held here reflect.
    ///
    /// # Errors
    /// `NotFound` when this store does not hold them.
    pub fn thread_fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        self.with_read(|c| {
            c.query_row(
                "SELECT fold_seq FROM threads_held WHERE artifact_id = ?1",
                params![aid.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(CoreError::NotFound)
        })
    }

    /// Applies to artifact `aid`'s threads held here each of `folds` past
    /// the newest they reflect, in order, as the instance's fold rewrites
    /// its own (`crate::viewers::fold`): a comment's author, a mention, who
    /// resolved a thread, a batch's sender, a page comment's authors, and a
    /// look (by viewer row; the new viewer's row is made, without a name,
    /// when this store lacks it). Answers the newest fold they now reflect.
    ///
    /// # Errors
    /// `NotFound` when this store does not hold them; the database's.
    pub fn fold_threads(&self, aid: &ArtifactId, folds: &[crate::app_data::Fold]) -> Result<i64> {
        let now = self.now();
        self.with_tx(|tx| {
            let id = aid.as_str();
            let mut mark: i64 = tx
                .query_row(
                    "SELECT fold_seq FROM threads_held WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(CoreError::NotFound)?;
            for f in folds {
                if f.seq > mark {
                    fold_thread_rows_in(tx, id, f, &now)?;
                    mark = f.seq;
                }
            }
            tx.execute(
                "UPDATE threads_held SET fold_seq = ?2 WHERE artifact_id = ?1",
                params![id, mark],
            )?;
            Ok(mark)
        })
    }

    /// The oldest `limit` operations the instance wrote of artifact
    /// `aid`'s moved threads for their own store, in order
    /// ([`link_moved_in`]). The host hands them there
    /// ([`Store::apply_thread_ops`]) and then drops them here
    /// ([`Store::threads_inbound_taken`]).
    pub fn threads_inbound(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        self.with_read(|c| ops_of(c, "threads_inbound", aid, limit))
    }

    /// Drops the operations for artifact `aid`'s own store up to `seq`,
    /// which it took.
    pub fn threads_inbound_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM threads_inbound WHERE artifact_id = ?1 AND seq <= ?2",
                params![aid.as_str(), seq],
            )?;
            Ok(())
        })
    }

    /// At artifact `aid`'s own store, applies `ops`, the instance's
    /// operations on its threads ([`Store::threads_inbound`] there), in
    /// their order, in one transaction, each once by its ID or `seq` (as
    /// [`Store::apply_clax_ops`]). Answers how many it applied. A
    /// `version.link` links a version to one of the artifact's threads, as
    /// a publish at the instance does where nothing moved; one marked
    /// `pending` (a live page's snapshot) settles the thread's pending
    /// address, linking it with that address's source, as a snapshot at
    /// the instance does. A link to a thread this store no longer holds
    /// (re-filed onto another page since) links nothing and counts as
    /// applied.
    ///
    /// # Errors
    /// `NotFound` when this store does not hold the artifact's threads;
    /// `thread_op` (invalid) for an operation of an unknown kind or naming
    /// another artifact's thread, and nothing is applied.
    pub fn apply_thread_ops(&self, aid: &ArtifactId, ops: &[ClaxOp]) -> Result<usize> {
        let now = self.now();
        let mut ops: Vec<&ClaxOp> = ops.iter().collect();
        ops.sort_by_key(|o| o.seq);
        self.with_tx(|tx| {
            let id = aid.as_str();
            if !held_in(tx, id)? {
                return Err(CoreError::NotFound);
            }
            let mut newest: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM thread_ops_applied WHERE artifact_id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            let mut applied = 0;
            for op in ops {
                let seen: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM thread_ops_applied WHERE op_id = ?1)",
                    params![op.op_id],
                    |r| r.get(0),
                )?;
                if seen || op.seq <= newest {
                    continue;
                }
                let bad = |m: &str| {
                    CoreError::invalid("thread_op", format!("{} ({}): {m}", op.op_id, op.kind))
                };
                match op.kind.as_str() {
                    "version.link" => {
                        #[derive(Deserialize)]
                        struct Link {
                            version_n: u32,
                            thread_id: String,
                            source: String,
                            at: String,
                            #[serde(default)]
                            pending: bool,
                        }
                        let l: Link = serde_json::from_value(op.body.clone())
                            .map_err(|e| bad(&e.to_string()))?;
                        let of: Option<String> = tx
                            .query_row(
                                "SELECT artifact_id FROM threads WHERE id = ?1",
                                params![l.thread_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        match of.as_deref() {
                            Some(a) if a != id => return Err(bad("a thread of another artifact")),
                            Some(_) => {
                                tx.execute(
                                    "INSERT OR IGNORE INTO version_threads
                                       (artifact_id, version_n, thread_id, source, created_at)
                                     VALUES (?1, ?2, ?3, CASE WHEN ?6 THEN COALESCE(
                                         (SELECT source FROM live_pending
                                           WHERE artifact_id = ?1 AND thread_id = ?3), ?4) ELSE ?4 END, ?5)",
                                    params![id, l.version_n, l.thread_id, l.source, l.at, l.pending],
                                )?;
                                if l.pending {
                                    tx.execute(
                                        "DELETE FROM live_pending WHERE artifact_id = ?1 AND thread_id = ?2",
                                        params![id, l.thread_id],
                                    )?;
                                }
                            }
                            // Re-filed onto another page since
                            // (crate::thread_transfer): the link was to a
                            // version of this page, which it left, and
                            // `version_threads` names only a thread this
                            // store holds. Nothing to link.
                            None => {}
                        }
                    }
                    "thread.delivery" => {
                        #[derive(Deserialize)]
                        struct Delivery {
                            thread_id: String,
                            sent_to_agent: bool,
                            target_session_id: Option<String>,
                        }
                        let d: Delivery = serde_json::from_value(op.body.clone())
                            .map_err(|e| bad(&e.to_string()))?;
                        tx.execute(
                            "UPDATE threads SET sent_to_agent = ?2, target_session_id = ?3
                              WHERE id = ?1 AND artifact_id = ?4",
                            params![d.thread_id, d.sent_to_agent, d.target_session_id, id],
                        )?;
                    }
                    "mention.add" => {
                        #[derive(Deserialize)]
                        struct Mention {
                            comment_id: String,
                            thread_id: String,
                            people: Vec<String>,
                        }
                        let m: Mention = serde_json::from_value(op.body.clone())
                            .map_err(|e| bad(&e.to_string()))?;
                        let ours: bool = tx.query_row(
                            "SELECT EXISTS (SELECT 1 FROM comments c JOIN threads t ON t.id = c.thread_id
                              WHERE c.id = ?1 AND c.thread_id = ?2 AND t.artifact_id = ?3)",
                            params![m.comment_id, m.thread_id, id],
                            |r| r.get(0),
                        )?;
                        // A comment deleted with its thread since: nothing
                        // to mark.
                        if ours {
                            for p in &m.people {
                                tx.execute(
                                    "INSERT OR IGNORE INTO mentions (comment_id, public_id) VALUES (?1, ?2)",
                                    params![m.comment_id, p],
                                )?;
                            }
                        }
                    }
                    _ => return Err(bad("an operation this build does not know")),
                }
                tx.execute(
                    "INSERT INTO thread_ops_applied (op_id, artifact_id, seq, applied_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![op.op_id, id, op.seq, now],
                )?;
                newest = op.seq;
                applied += 1;
            }
            Ok(applied)
        })
    }

    /// The oldest `limit` operations of artifact `aid`'s outbox, in order.
    pub fn clax_outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        self.with_read(|c| ops_of(c, "clax_outbox", aid, limit))
    }

    /// Drops artifact `aid`'s outbox operations up to `seq`, which the
    /// instance took.
    pub fn clax_outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM clax_outbox WHERE artifact_id = ?1 AND seq <= ?2",
                params![aid.as_str(), seq],
            )?;
            Ok(())
        })
    }

    /// Applies `ops`, artifact `aid`'s own store's outbox operations, in
    /// their order, in one transaction: each one this store applied
    /// already (its ID recorded, or a `seq` at or below the newest applied
    /// of `aid`) is passed over. Answers how many it applied. Acts on
    /// `aid` alone: an operation naming another artifact is refused.
    ///
    /// # Errors
    /// `clax_op` (invalid) for an operation of an unknown kind or one
    /// naming another artifact, and nothing is applied; the database's.
    pub fn apply_clax_ops(&self, aid: &ArtifactId, ops: &[ClaxOp]) -> Result<usize> {
        self.apply_clax_ops_touched(aid, ops).map(|(n, _)| n)
    }

    /// [`Store::apply_clax_ops`], with what the operations applied changed
    /// of agents' deliveries, for the caller to tell their sessions.
    ///
    /// # Errors
    /// As [`Store::apply_clax_ops`].
    pub fn apply_clax_ops_touched(
        &self,
        aid: &ArtifactId,
        ops: &[ClaxOp],
    ) -> Result<(usize, clax_core::feedback::Touched)> {
        let now = self.now();
        let mut touched = clax_core::feedback::Touched::default();
        let mut ops: Vec<&ClaxOp> = ops.iter().collect();
        ops.sort_by_key(|o| o.seq);
        self.with_tx(|tx| {
            let id = aid.as_str();
            let mut newest: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM clax_ops_applied WHERE artifact_id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            let mut applied = 0;
            for op in ops {
                let seen: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM clax_ops_applied WHERE op_id = ?1)",
                    params![op.op_id],
                    |r| r.get(0),
                )?;
                if seen || op.seq <= newest {
                    continue;
                }
                self.apply_clax_op(tx, id, op, &mut touched)?;
                tx.execute(
                    "INSERT INTO clax_ops_applied (op_id, artifact_id, seq, applied_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![op.op_id, id, op.seq, now],
                )?;
                newest = op.seq;
                applied += 1;
            }
            Ok(applied)
        })
        .map(|n| (n, touched))
    }

    fn apply_clax_op(
        &self,
        tx: &rusqlite::Transaction<'_>,
        aid: &str,
        op: &ClaxOp,
        touched: &mut clax_core::feedback::Touched,
    ) -> Result<()> {
        let bad =
            |m: &str| CoreError::invalid("clax_op", format!("{} ({}): {m}", op.op_id, op.kind));
        match op.kind.as_str() {
            "audit" => {
                let a: AuditOp =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                if a.artifact.as_deref() != Some(aid) {
                    return Err(bad("an audit record of another artifact"));
                }
                let ids = clax_core::audit::AuditIds {
                    artifact: a.artifact,
                    artifact2: a.artifact2,
                    thread: a.thread,
                    session: a.session,
                    question: a.question,
                    call: a.call,
                    origin: a.origin,
                };
                self.record_audit_row(tx, &a.at, &a.kind, &a.actor, &ids, &a.body)
            }
            "thread.resolve" | "thread.delete" => {
                #[derive(Deserialize)]
                struct Gone {
                    thread_id: String,
                    ctx: clax_core::audit::AuditCtx,
                }
                let g: Gone =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                let known: Option<String> = tx
                    .query_row(
                        "SELECT artifact_id FROM thread_summaries WHERE thread_id = ?1",
                        params![g.thread_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if known.as_deref().is_some_and(|a| a != aid)
                    && !crate::thread_transfer::crossing_to_in(tx, &g.thread_id, aid)?
                {
                    return Err(bad("a thread of another artifact"));
                }
                if op.kind == "thread.resolve" {
                    crate::thread_rows::resolved_here(self, tx, &g.ctx, aid, &g.thread_id, touched)
                } else {
                    crate::thread_rows::deleted_here(self, tx, &g.ctx, &g.thread_id, touched)
                }
            }
            "quickstart.stop" => {
                let at = op
                    .body
                    .get("at")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| bad("no time"))?;
                tx.execute(
                    "UPDATE quickstarts SET stopped_at = ?2 WHERE artifact_id = ?1 AND stopped_at IS NULL",
                    params![aid, at],
                )?;
                Ok(())
            }
            "inbox.reply" => {
                #[derive(Deserialize)]
                struct Reply {
                    comment_id: String,
                    thread_id: String,
                    session_id: Option<String>,
                    body: String,
                    at: String,
                    people: Vec<String>,
                }
                let r: Reply =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                crate::inbox::note_reply_among(
                    tx,
                    &r.comment_id,
                    &r.thread_id,
                    aid,
                    r.session_id.as_deref(),
                    &r.body,
                    &r.at,
                    |pid| Ok(r.people.iter().any(|p| p == pid)),
                )?;
                Ok(())
            }
            "comment.mentions" => {
                #[derive(Deserialize)]
                struct Mentions {
                    comment_id: String,
                    thread_id: String,
                    body: String,
                }
                let m: Mentions =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                let people = crate::threads::mentioned_in(tx, &m.body)?;
                if people.is_empty() {
                    return Ok(());
                }
                let body = serde_json::json!({
                    "comment_id": m.comment_id,
                    "thread_id": m.thread_id,
                    "people": people,
                });
                tx.execute(
                    "INSERT INTO threads_inbound (op_id, artifact_id, kind, body_json, created_at)
                     VALUES (?1, ?2, 'mention.add', ?3, ?4)",
                    params![
                        clax_core::ids::new_ulid(),
                        aid,
                        body.to_string(),
                        self.now()
                    ],
                )?;
                Ok(())
            }
            "inbox.look" => {
                #[derive(Deserialize)]
                struct Look {
                    viewer_id: String,
                    thread_ids: Vec<String>,
                    at: String,
                }
                let l: Look =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                crate::inbox::read_by_look(tx, &l.viewer_id, aid, &l.thread_ids, &l.at)
            }
            "thread.summary" => {
                #[derive(Deserialize)]
                struct Summary {
                    thread_id: String,
                    fold_seq: i64,
                    summary: Option<ThreadSummary>,
                }
                let m: Summary =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                apply_summary_in(tx, aid, &m.thread_id, m.fold_seq, m.summary.as_ref()).map_err(
                    |e| match e {
                        CoreError::Invalid { message, .. } => bad(&message),
                        e => e,
                    },
                )
            }
            "comment.sends" => {
                let m: crate::comment_sends::SendsOp =
                    serde_json::from_value(op.body.clone()).map_err(|e| bad(&e.to_string()))?;
                self.comment_sends_in(tx, aid, &m, touched)
                    .map_err(|e| match e {
                        CoreError::Invalid { message, .. } => bad(&message),
                        e => e,
                    })
            }
            _ => Err(bad("an operation this build does not know")),
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
