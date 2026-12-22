//! A queue's consumers: named workers of its reports, each with a token
//! (`cxk_<queue ID>.<consumer ID>.<secret>`, kept as its SHA-256) that acts
//! on that queue's consumer routes alone. The IDs in the token name those
//! routes; the secret alone authenticates it.
//!
//! A report is sent to at most one consumer (`threads.consumer_id`), by a
//! person ([`Store::send_report`]); it stays sent across state changes. A
//! consumer is offered a report ([`OFFERED`]) while the report is `open`, is
//! sent to it (or, for an `auto` consumer, to no consumer), and the
//! consumer has not released it since the report's last news: a reporter's
//! comment, a reopen, or a send. A lease that lapses unreleased leaves it
//! offered. A consumer reads the reports it is offered or has ever
//! claimed, claims only one offered to it now, and writes to them under
//! its own lease as an agent does.

use super::super::threads::{AUTHOR_AGENT, NewComment};
use super::{
    LIVE_CLAIM, REPORT_SELECT, Visibility, check_fence_in, check_lease_in, current_in, queue_in,
    queue_record, report_artifact_in, report_in, report_row, reports_of,
};
use crate::Store;
use clax_core::attribution::Attribution;
use clax_core::audit::{Actor, AuditCtx, AuditKind};
use clax_core::feedback::Touched;
use clax_core::queue::{
    CONSUMER_TOKEN_PREFIX, Consumer, ConsumerMode, Lease, Report, check_consumer_name,
};
use clax_core::secret::Secret;
use clax_core::{CoreError, Result, new_ulid};
use rusqlite::{Connection, OptionalExtension, params};

/// Whether report `t` is offered to consumer `?3` (whose mode is `auto`
/// when `?4`) at `?2`. The report's news is the latest of its send, its
/// reporters' comments and its reopens.
pub(super) const OFFERED: &str = "t.status = 'open' AND t.report_phase IS NOT 'fix_proposed'
    AND (t.consumer_id = ?3 OR (t.consumer_id IS NULL AND ?4))
    AND NOT EXISTS (SELECT 1 FROM queue_claims r WHERE r.thread_id = t.id AND r.session_id = ?3
      AND r.released_at > MAX(COALESCE(t.consumer_sent_at, ''),
        COALESCE((SELECT MAX(m.created_at) FROM comments m WHERE m.thread_id = t.id
          AND (m.reporter_id IS NOT NULL OR m.report_capture > 0)), '')))";

const CONSUMER_SELECT: &str = "SELECT id, queue_id, name, mode, created_at FROM queue_consumers";

fn consumer_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Consumer> {
    let mode: String = r.get(3)?;
    Ok(Consumer {
        id: r.get(0)?,
        queue_id: r.get(1)?,
        name: r.get(2)?,
        mode: ConsumerMode::parse(&mode).unwrap_or(ConsumerMode::Manual),
        created_at: r.get(4)?,
    })
}

pub(super) fn consumer_in(c: &Connection, qid: &str, cid: &str) -> Result<Option<Consumer>> {
    Ok(c.prepare_cached(&format!(
        "{CONSUMER_SELECT} WHERE id = ?1 AND queue_id = ?2"
    ))?
    .query_row(params![cid, qid], consumer_row)
    .optional()?)
}

/// Whether consumer `k` sees report `tid` on `c` at `now`: it is offered
/// the report, or has claimed it.
pub(super) fn sees_in(c: &Connection, k: &Consumer, tid: &str, now: &str) -> Result<bool> {
    Ok(c.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM threads t JOIN artifacts a ON a.id = t.artifact_id
            JOIN external_artifacts x ON x.artifact_id = t.artifact_id
            WHERE a.deleted_at IS NULL AND t.queue_id = ?1 AND t.id = ?5
              AND (({OFFERED} AND NOT {LIVE_CLAIM})
                OR EXISTS (SELECT 1 FROM queue_claims h WHERE h.thread_id = t.id
                  AND h.session_id = ?3)))"
    ))?
    .query_row(
        params![k.queue_id, now, k.id, k.mode == ConsumerMode::Auto, tid],
        |r| r.get(0),
    )?)
}

/// Whether consumer `k` is offered report `tid` on `c` at `now`.
pub(super) fn offered_in(c: &Connection, k: &Consumer, tid: &str, now: &str) -> Result<bool> {
    Ok(c.prepare_cached(&format!(
        "SELECT EXISTS(SELECT 1 FROM threads t JOIN artifacts a ON a.id = t.artifact_id
            JOIN external_artifacts x ON x.artifact_id = t.artifact_id
            WHERE a.deleted_at IS NULL AND t.queue_id = ?1 AND t.id = ?5
              AND {OFFERED} AND NOT {LIVE_CLAIM})"
    ))?
    .query_row(
        params![k.queue_id, now, k.id, k.mode == ConsumerMode::Auto, tid],
        |r| r.get(0),
    )?)
}

/// Who consumer `k`'s comments act for (docs/contract.md "Attribution"):
/// the member whose credentials the call came with, whom `ctx`'s actor
/// names, or, through the consumer's token, the member who added it.
pub(super) fn acts_for_in(c: &Connection, ctx: &AuditCtx, k: &Consumer) -> Result<Attribution> {
    if let Actor::Consumer {
        person: Some(p), ..
    } = &ctx.actor
    {
        return Ok(Attribution::of_token(p));
    }
    let added_by: String = c
        .prepare_cached("SELECT added_by FROM queue_consumers WHERE id = ?1")?
        .query_row(params![k.id], |r| r.get(0))
        .optional()?
        .ok_or(CoreError::NotFound)?;
    Ok(Attribution::of_token(&added_by))
}

/// Consumer `k`'s comment `body`, as an agent's with its name, acting for
/// `acts_for` ([`acts_for_in`]).
pub(super) fn comment_of(k: &Consumer, acts_for: Attribution, body: String) -> NewComment {
    NewComment {
        author_kind: AUTHOR_AGENT,
        author_name: k.name.clone(),
        author_public_id: None,
        via_session_id: None,
        agent_for: Some(acts_for),
        body,
        via_page: false,
    }
}

impl Store {
    /// Makes a consumer of queue `qid` named `name` in `mode`, added by
    /// `by` (for whom its comments through its token act), and its token
    /// ([`CONSUMER_TOKEN_PREFIX`]), of which only the SHA-256 is kept.
    /// Recorded as `queue.update {queue_id, op: "consumer", consumer_id,
    /// consumer_name, mode}`.
    ///
    /// # Errors
    /// [`CoreError::NotAMember`] for no such queue; `invalid_name` for a
    /// bad name; `name_taken` for a name another of its consumers has.
    pub fn create_consumer(
        &self,
        ctx: &AuditCtx,
        qid: &str,
        by: &Attribution,
        name: &str,
        mode: ConsumerMode,
    ) -> Result<(Consumer, Secret)> {
        let name = check_consumer_name(name)?;
        let now = self.now();
        let id = new_ulid();
        let token = clax_core::secret::token(&format!("{CONSUMER_TOKEN_PREFIX}{qid}.{id}."));
        self.with_tx(|tx| {
            queue_in(tx, qid)?.ok_or(CoreError::NotAMember)?;
            let taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM queue_consumers WHERE queue_id = ?1 AND name = ?2)",
                params![qid, name],
                |r| r.get(0),
            )?;
            if taken {
                return Err(CoreError::invalid(
                    "name_taken",
                    format!("the queue has a consumer named {name}"),
                ));
            }
            tx.execute(
                "INSERT INTO queue_consumers
                   (id, queue_id, name, mode, token_sha256, added_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    qid,
                    name,
                    mode.as_str(),
                    token.sha256_hex(),
                    by.token(),
                    now
                ],
            )?;
            let rec = queue_record(AuditKind::QueueUpdate, &now, qid)
                .with("op", "consumer")
                .with("consumer_id", id.as_str())
                .with("consumer_name", name.as_str())
                .with("mode", mode.as_str());
            self.record_audit(tx, ctx, rec)?;
            Ok(())
        })?;
        let k = Consumer {
            id,
            queue_id: qid.to_string(),
            name,
            mode,
            created_at: now,
        };
        Ok((k, token))
    }

    /// Queue `qid`'s consumers, oldest first.
    ///
    /// # Errors
    /// Database errors.
    pub fn consumers(&self, qid: &str) -> Result<Vec<Consumer>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(&format!(
                "{CONSUMER_SELECT} WHERE queue_id = ?1 ORDER BY created_at, id"
            ))?
            .query_map(params![qid], consumer_row)?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Consumer `cid` of live queue `qid`.
    ///
    /// # Errors
    /// Database errors.
    pub fn consumer(&self, qid: &str, cid: &str) -> Result<Option<Consumer>> {
        self.with_read(|c| match queue_in(c, qid)? {
            Some(_) => consumer_in(c, qid, cid),
            None => Ok(None),
        })
    }

    /// The consumer whose token's SHA-256 (lowercase hex) is `sha256`,
    /// while its queue is live.
    ///
    /// # Errors
    /// Database errors.
    pub fn consumer_by_token(&self, sha256: &str) -> Result<Option<Consumer>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT k.id, k.queue_id, k.name, k.mode, k.created_at
                 FROM queue_consumers k JOIN queues q ON q.id = k.queue_id
                 WHERE k.token_sha256 = ?1 AND q.deleted_at IS NULL",
            )?
            .query_row(params![sha256], consumer_row)
            .optional()?)
        })
    }

    /// Sets consumer `cid` of queue `qid` to `mode`, recorded as
    /// `queue.update {queue_id, op: "consumer_mode", consumer_id, mode}`;
    /// a change to nothing records nothing.
    ///
    /// # Errors
    /// `NotFound` for no such consumer of the queue.
    pub fn set_consumer_mode(
        &self,
        ctx: &AuditCtx,
        qid: &str,
        cid: &str,
        mode: ConsumerMode,
    ) -> Result<Consumer> {
        let now = self.now();
        self.with_tx(|tx| {
            let mut k = consumer_in(tx, qid, cid)?.ok_or(CoreError::NotFound)?;
            if k.mode != mode {
                tx.execute(
                    "UPDATE queue_consumers SET mode = ?2 WHERE id = ?1",
                    params![cid, mode.as_str()],
                )?;
                let rec = queue_record(AuditKind::QueueUpdate, &now, qid)
                    .with("op", "consumer_mode")
                    .with("consumer_id", cid)
                    .with("mode", mode.as_str());
                self.record_audit(tx, ctx, rec)?;
                k.mode = mode;
            }
            Ok(k)
        })
    }

    /// Deletes consumer `cid` of queue `qid`: its token ends, its live
    /// leases end (each recorded as `queue.release {queue_id, thread_id,
    /// consumer, lease_id, reason: "consumer_removed"}`), and the reports
    /// sent to it are sent to no consumer. Recorded as `queue.update
    /// {queue_id, op: "remove_consumer", consumer_id, consumer_name}`.
    /// Answers the reports whose lease or consumer changed.
    ///
    /// # Errors
    /// `NotFound` for no such consumer of the queue.
    pub fn delete_consumer(&self, ctx: &AuditCtx, qid: &str, cid: &str) -> Result<Vec<String>> {
        let now = self.now();
        self.with_tx(|tx| {
            let k = consumer_in(tx, qid, cid)?.ok_or(CoreError::NotFound)?;
            let held: Vec<String> = tx
                .prepare(
                    "SELECT thread_id FROM queue_claims WHERE session_id = ?1 AND NOT released
                     ORDER BY thread_id",
                )?
                .query_map(params![cid], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut changed = Vec::new();
            for tid in held {
                let Some(cur) =
                    current_in(tx, &tid, &now)?.filter(|c| c.live && c.session_id == cid)
                else {
                    continue;
                };
                let aid: String = tx.query_row(
                    "SELECT artifact_id FROM threads WHERE id = ?1",
                    params![tid],
                    |r| r.get(0),
                )?;
                let mut rec = cur
                    .on(queue_record(AuditKind::QueueRelease, &now, qid)
                        .with("thread_id", tid.as_str()))
                    .with("lease_id", cur.lease_id.as_str())
                    .with("reason", "consumer_removed");
                rec.ids.artifact = Some(aid);
                rec.ids.thread = Some(tid.clone());
                self.record_audit(tx, ctx, rec)?;
                changed.push(tid);
            }
            tx.execute(
                "UPDATE queue_claims SET released = 1 WHERE session_id = ?1",
                params![cid],
            )?;
            let sent: Vec<String> = tx
                .prepare("SELECT id FROM threads WHERE consumer_id = ?1")?
                .query_map(params![cid], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            tx.execute(
                "UPDATE threads SET consumer_id = NULL WHERE consumer_id = ?1",
                params![cid],
            )?;
            tx.execute("DELETE FROM queue_consumers WHERE id = ?1", params![cid])?;
            let rec = queue_record(AuditKind::QueueUpdate, &now, qid)
                .with("op", "remove_consumer")
                .with("consumer_id", cid)
                .with("consumer_name", k.name.as_str());
            self.record_audit(tx, ctx, rec)?;
            for t in sent {
                if !changed.contains(&t) {
                    changed.push(t);
                }
            }
            Ok(changed)
        })
    }

    /// A triage person (`name`, `public_id`) sends report `tid` of queue
    /// `qid` to consumer `to`, or with `None` to no consumer: news for the
    /// report, which a consumer that released it is offered again. A live
    /// lease another holder has on it ends as [`Store::release_as_person`]
    /// ends one, with a note naming the send. Recorded as `queue.send
    /// {queue_id, thread_id, consumer, consumer_name?}` (`consumer` null
    /// for none). Answers the report, and the sessions woken when a lease
    /// ended (`None` when none did).
    ///
    /// # Errors
    /// [`CoreError::NotAMember`] for no such queue; `NotFound` for no such
    /// report of it, or no such consumer of it.
    pub fn send_report(
        &self,
        ctx: &AuditCtx,
        qid: &str,
        tid: &str,
        to: Option<&str>,
        name: &str,
        public_id: Option<&str>,
    ) -> Result<(Report, Option<Touched>)> {
        let now = self.now();
        let woken = self.with_tx(|tx| {
            queue_in(tx, qid)?.ok_or(CoreError::NotAMember)?;
            let aid = report_artifact_in(tx, qid, tid)?;
            let k = match to {
                Some(cid) => Some(consumer_in(tx, qid, cid)?.ok_or(CoreError::NotFound)?),
                None => None,
            };
            tx.execute(
                "UPDATE threads SET consumer_id = ?2, consumer_sent_at = ?3 WHERE id = ?1",
                params![tid, to, now],
            )?;
            let mut rec = queue_record(AuditKind::QueueSend, &now, qid)
                .with("thread_id", tid)
                .with("consumer", to);
            if let Some(k) = &k {
                rec = rec.with("consumer_name", k.name.as_str());
            }
            rec.ids.artifact = Some(aid);
            rec.ids.thread = Some(tid.to_string());
            self.record_audit(tx, ctx, rec)?;
            let note = match &k {
                Some(k) => format!("Sent to {}: released the claim.", k.name),
                None => "Sent to no consumer: released the claim.".to_string(),
            };
            self.release_as_person_in(tx, ctx, qid, tid, name, public_id, note, &now, |h| {
                Some(h) != to
            })
        })?;
        let report = self
            .report(qid, tid, Visibility::All)?
            .ok_or(CoreError::NotFound)?;
        Ok((report, woken))
    }

    /// The oldest report consumer `kid` of queue `qid` is offered, by when
    /// it was filed, read with the consumer as it is now.
    ///
    /// # Errors
    /// `NotFound` for no such consumer of a live queue.
    pub fn next_for_consumer(&self, qid: &str, kid: &str) -> Result<Option<Report>> {
        let now = self.now();
        self.with_read(|c| {
            queue_in(c, qid)?.ok_or(CoreError::NotFound)?;
            let k = consumer_in(c, qid, kid)?.ok_or(CoreError::NotFound)?;
            let row = c
                .prepare_cached(&format!(
                    "{REPORT_SELECT} AND {OFFERED} AND NOT {LIVE_CLAIM}
                     ORDER BY t.created_at, t.id LIMIT 1"
                ))?
                .query_row(
                    params![k.queue_id, now, k.id, k.mode == ConsumerMode::Auto],
                    report_row,
                )
                .optional()?;
            Ok(reports_of(c, row.into_iter().collect(), &now, Visibility::All)?.pop())
        })
    }

    /// Report `tid` as consumer `k` reads it: one it is offered or has
    /// claimed.
    ///
    /// # Errors
    /// `NotFound` for any other.
    pub fn consumer_report(&self, k: &Consumer, tid: &str) -> Result<Report> {
        let now = self.now();
        self.with_read(|c| {
            let q = queue_in(c, &k.queue_id)?.ok_or(CoreError::NotAMember)?;
            if !sees_in(c, k, tid, &now)? {
                return Err(CoreError::NotFound);
            }
            report_in(c, &q, tid, Visibility::All, &now)?.ok_or(CoreError::NotFound)
        })
    }

    /// Consumer `k` claims report `tid` as [`Store::claim`] claims one for
    /// a session, keyed by the consumer; it owns no thread. It claims only a
    /// report offered to it now, and no claim of it takes another: a
    /// second process of the consumer is refused. Recorded as
    /// `queue.claim {queue_id, thread_id, consumer, lease_id, fence,
    /// expires_at}`.
    ///
    /// # Errors
    /// [`Store::claim`]'s; [`CoreError::ThreadTaken`] while any live lease
    /// holds it, its own included; `NotFound` for a report not offered to
    /// it, or a consumer that is gone.
    pub fn claim_as_consumer(&self, ctx: &AuditCtx, k: &Consumer, tid: &str) -> Result<Lease> {
        self.claim_by(ctx, &k.queue_id, tid, &k.id, Some(k))
    }

    /// Extends consumer `k`'s live lease on report `tid`, as
    /// [`Store::renew`] does a session's; with `fence`, only the lease it
    /// names.
    ///
    /// # Errors
    /// [`Store::renew`]'s; `NotFound` for a report it does not see;
    /// [`CoreError::LeaseLost`] under another fence.
    pub fn renew_as_consumer(&self, k: &Consumer, tid: &str, fence: Option<u64>) -> Result<Lease> {
        self.consumer_report(k, tid)?;
        self.renew_fenced(&k.queue_id, tid, &k.id, fence)
    }

    /// Consumer `k` releases its live lease on report `tid`: the report is
    /// open again, and not offered to `k` again until its next news unless
    /// `retry`. Its `note` (blank is none) is posted as its comment for the
    /// queue's members alone (`triage_only`). Recorded as `queue.release
    /// {queue_id, thread_id, consumer, lease_id, reason: "explicit"}`. With
    /// `fence`, only the lease it names.
    ///
    /// # Errors
    /// [`Store::check_lease`]'s; `NotFound` for a report it does not see;
    /// `invalid_comment` for a bad note; [`CoreError::LeaseLost`] under
    /// another fence.
    pub fn release_as_consumer(
        &self,
        ctx: &AuditCtx,
        k: &Consumer,
        tid: &str,
        note: Option<String>,
        retry: bool,
        fence: Option<u64>,
    ) -> Result<Report> {
        let qid = k.queue_id.as_str();
        self.consumer_report(k, tid)?;
        self.check_lease(qid, tid, &k.id)?;
        let note = note.filter(|n| !n.trim().is_empty());
        let now = self.now();
        self.with_tx(|tx| {
            let aid = report_artifact_in(tx, qid, tid)?;
            check_lease_in(tx, tid, &k.id, &now)?;
            check_fence_in(tx, tid, fence, &now)?;
            let cur = current_in(tx, tid, &now)?
                .filter(|c| c.live && c.session_id == k.id)
                .ok_or(CoreError::LeaseLost)?;
            tx.execute(
                "UPDATE queue_claims SET released = 1, released_at = ?3
                 WHERE thread_id = ?1 AND session_id = ?2",
                params![tid, k.id, (!retry).then_some(now.as_str())],
            )?;
            if let Some(n) = note {
                let acts_for = acts_for_in(tx, ctx, k)?;
                let (c, _) = self.add_comment_in(tx, ctx, tid, comment_of(k, acts_for, n))?;
                tx.execute(
                    "UPDATE comments SET triage_only = 1 WHERE id = ?1",
                    params![c.id],
                )?;
            }
            let mut rec = cur
                .on(queue_record(AuditKind::QueueRelease, &now, qid).with("thread_id", tid))
                .with("lease_id", cur.lease_id.as_str())
                .with("reason", "explicit");
            rec.ids.artifact = Some(aid);
            rec.ids.thread = Some(tid.to_string());
            self.record_audit(tx, ctx, rec)?;
            Ok(())
        })?;
        self.report(qid, tid, Visibility::All)?
            .ok_or(CoreError::NotFound)
    }
}
