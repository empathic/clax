//! What a person's comment sends to agents (spec §10, §11): `@agent` sends
//! its thread to every agent it reaches, `@name` sends it to each live
//! agent named that reaches the artifact, and a comment on a thread sent
//! already joins it.
//!
//! The decision reads the instance's sessions, grants and watches, so it
//! is the instance's alone. A comment of an artifact whose threads its own
//! store holds ([`crate::thread_rows`]) is written there, which puts a
//! `comment.sends` operation in its outbox in the comment's transaction
//! ([`note_sends`]); the instance applies it once, deciding and making the
//! sends in the same transaction as it records the operation applied
//! ([`Store::comment_sends_in`]), wherever the comment was written (the
//! instance's request, or a clax's own server, which holds no sessions).

use crate::Store;
use crate::thread_rows::{ThreadSummary, held_in, outbox_put, summary_in};
use clax_core::audit::AuditCtx;
use clax_core::feedback::Touched;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

/// Whether a send or `@name` reaches a live session on an artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedReach {
    /// It may read and watch the artifact.
    Yes,
    /// Its rights do not let it read the artifact (spec §10: 400
    /// `agent_cannot_read`).
    CannotRead,
    /// It may read it but not watch it, or it is a person's agent and the
    /// artifact is a live page (which no person's agent sees, L10), or its
    /// grant has ended: an `@name` is reported unresolved.
    No,
}

/// A `comment.sends` operation's body: a person's comment written at an
/// artifact's own store, and its thread's summary as that write left it,
/// which the instance takes in before it decides (the write's own
/// `thread.summary` follows in the outbox, later in order).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SendsOp {
    pub thread_id: String,
    pub comment_id: String,
    pub body: String,
    pub via_page: bool,
    pub ctx: AuditCtx,
    pub fold_seq: i64,
    pub summary: Option<ThreadSummary>,
}

/// At an artifact's own store, puts the `comment.sends` operation of
/// person's comment `comment_id` on thread `thread_id` of artifact `aid`
/// in the outbox, in the comment's transaction `tx`, after the comment's
/// rows (and a reopen it made) are written. Nothing where the artifact's
/// threads are this store's own, where the comment's request decides its
/// sends.
#[allow(clippy::too_many_arguments)]
pub(crate) fn note_sends(
    tx: &Connection,
    ctx: &AuditCtx,
    aid: &str,
    thread_id: &str,
    comment_id: &str,
    body: &str,
    via_page: bool,
    now: &str,
) -> Result<()> {
    if !held_in(tx, aid)? {
        return Ok(());
    }
    let fold_seq: i64 = tx
        .query_row(
            "SELECT fold_seq FROM threads_held WHERE artifact_id = ?1",
            params![aid],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let op = SendsOp {
        thread_id: thread_id.to_string(),
        comment_id: comment_id.to_string(),
        body: body.to_string(),
        via_page,
        ctx: ctx.clone(),
        fold_seq,
        summary: summary_in(tx, thread_id)?,
    };
    let body = serde_json::to_value(&op)
        .map_err(|e| CoreError::invalid("clax_op", format!("a comment's sends: {e}")))?;
    outbox_put(tx, aid, "comment.sends", &body, now)
}

/// Every live session's ID and name, for `@name`, read in `c`.
fn live_agent_names_in(c: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = c.prepare_cached(
        "SELECT id, name FROM sessions WHERE ended_at IS NULL AND name IS NOT NULL
         ORDER BY started_at, id",
    )?;
    Ok(stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Every display name viewers have, read in `c`.
fn viewer_names_in(c: &Connection) -> Result<Vec<String>> {
    let mut stmt = c.prepare_cached(
        "SELECT display_name FROM viewers WHERE display_name IS NOT NULL AND display_name != ''",
    )?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?)
}

/// [`Store::named_agent_reaches`] read in `c`.
pub(crate) fn named_agent_reaches_in(
    c: &Connection,
    sid: &str,
    aid: &str,
    live_page: bool,
) -> Result<NamedReach> {
    use clax_core::rights::RightType;
    let grant: Option<Option<String>> = c
        .query_row(
            "SELECT grant_id FROM sessions WHERE id = ?1",
            params![sid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(grant) = grant else {
        return Ok(NamedReach::No);
    };
    let Some(grant) = grant else {
        return Ok(NamedReach::Yes);
    };
    if live_page {
        return Ok(NamedReach::No);
    }
    let gc = match crate::people::grant_caller_in(c, &grant, Some(sid)) {
        Ok(gc) => gc,
        Err(CoreError::Invalid { .. }) => return Ok(NamedReach::No),
        Err(e) => return Err(e),
    };
    let own = |x: &str| {
        c.query_row(
            "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND person IS ?2)",
            params![x, gc.person.as_deref()],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    };
    if !gc
        .rights
        .allows(RightType::Artifacts, "read", Some(aid), &own)
    {
        return Ok(NamedReach::CannotRead);
    }
    Ok(
        if gc
            .rights
            .allows(RightType::Comments, "watch", Some(aid), &own)
        {
            NamedReach::Yes
        } else {
            NamedReach::No
        },
    )
}

/// The live agents `body` names with `@name` on artifact `aid` that the
/// mention reaches ([`named_agent_reaches_in`]), and the `@name`s that
/// reached none, read in `c`: those naming no live agent and no viewer, and
/// those of an agent the mention does not reach.
fn named_in(
    c: &Connection,
    aid: &str,
    body: &str,
    live_page: bool,
) -> Result<(Vec<String>, Vec<String>)> {
    if !body.contains('@') {
        return Ok((Vec::new(), Vec::new()));
    }
    let live = live_agent_names_in(c)?;
    let names: Vec<String> = live.iter().map(|(_, n)| n.clone()).collect();
    let (mut sids, mut unresolved) = (Vec::new(), Vec::new());
    for name in clax_core::mentions::agent_mentions(body, &names) {
        let Some((sid, _)) = live.iter().find(|(_, n)| *n == name) else {
            continue;
        };
        if named_agent_reaches_in(c, sid, aid, live_page)? != NamedReach::Yes {
            unresolved.push(name);
            continue;
        }
        sids.push(sid.clone());
    }
    if !clax_core::mentions::unresolved_mentions(body, &names, &[]).is_empty() {
        let viewers = viewer_names_in(c)?;
        unresolved.extend(clax_core::mentions::unresolved_mentions(
            body, &names, &viewers,
        ));
    }
    Ok((sids, unresolved))
}

impl Store {
    /// Whether a send or `@name` reaches live session `sid` on artifact
    /// `aid` (spec §10, §11): always for the owner's agents; for a person's
    /// agent only off live pages (`live_page`) and where its rights allow
    /// reading and watching the artifact. Reaching another person's agent
    /// makes a routing request (M18), which the store's send does.
    ///
    /// # Errors
    /// The store's.
    pub fn named_agent_reaches(
        &self,
        sid: &str,
        aid: &ArtifactId,
        live_page: bool,
    ) -> Result<NamedReach> {
        self.with_read(|c| named_agent_reaches_in(c, sid, aid.as_str(), live_page))
    }

    /// The live agents a person's comment `body` names with `@name` on
    /// artifact `aid` (spec §11), each given a direct watch when it has
    /// none (recorded under `ctx`, the commenter's), in one transaction;
    /// and the `@name`s that reached no live agent (`unresolved_mentions`).
    ///
    /// # Errors
    /// The store's.
    pub fn resolve_named(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        body: &str,
        live_page: bool,
    ) -> Result<(Vec<String>, Vec<String>)> {
        if !body.contains('@') {
            return Ok((Vec::new(), Vec::new()));
        }
        self.with_tx(|tx| self.resolve_named_in(tx, ctx, aid, body, live_page))
    }

    /// The `@name`s of `body` that reach no live agent on artifact `aid`,
    /// as [`Store::resolve_named`] reports them, written nowhere: what a
    /// comment whose sends the instance makes from the outbox answers.
    ///
    /// # Errors
    /// The store's.
    pub fn unresolved_named(
        &self,
        aid: &ArtifactId,
        body: &str,
        live_page: bool,
    ) -> Result<Vec<String>> {
        self.with_read(|c| Ok(named_in(c, aid.as_str(), body, live_page)?.1))
    }

    fn resolve_named_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        body: &str,
        live_page: bool,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let (sids, unresolved) = named_in(tx, aid.as_str(), body, live_page)?;
        for sid in &sids {
            crate::watches::ensure_watch_in(self, tx, ctx, sid, aid)?;
        }
        Ok((sids, unresolved))
    }

    /// At the instance, a `comment.sends` operation of artifact `aid` in
    /// `tx`, the transaction that records it applied: its thread's summary
    /// taken in, then the comment's sends decided as its request decides
    /// them at one store and made, under the commenter's `ctx`. A send the
    /// store refuses (the thread resolved or deleted since) is left out,
    /// rolled back alone, so the outbox goes on; what the sends changed of
    /// agents' deliveries is merged into `touched`.
    ///
    /// # Errors
    /// The store's; `clax_op` for a thread of another artifact.
    pub(crate) fn comment_sends_in(
        &self,
        tx: &Transaction<'_>,
        aid: &str,
        op: &SendsOp,
        touched: &mut Touched,
    ) -> Result<()> {
        crate::thread_rows::apply_summary_in(
            tx,
            aid,
            &op.thread_id,
            op.fold_seq,
            op.summary.as_ref(),
        )?;
        let known: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM thread_facts WHERE id = ?1 AND artifact_id = ?2)",
            params![op.thread_id, aid],
            |r| r.get(0),
        )?;
        if !known {
            return Ok(());
        }
        tx.execute_batch("SAVEPOINT comment_sends")?;
        let mut made = Touched::default();
        match self.sends_in(tx, aid, op, &mut made) {
            Ok(()) => {
                tx.execute_batch("RELEASE comment_sends")?;
                touched.merge(made);
                Ok(())
            }
            Err(e @ (CoreError::Invalid { .. } | CoreError::NotFound)) => {
                tx.execute_batch("ROLLBACK TO comment_sends; RELEASE comment_sends")?;
                tracing::warn!(
                    artifact = aid,
                    thread = op.thread_id.as_str(),
                    error = %e,
                    "a comment's sends were refused"
                );
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// The sends of `op`'s comment, decided from the instance's rows in
    /// `tx`: `@agent` routes to every agent it reaches (M18), a comment on
    /// a thread sent already joins it unless it names agents, and `@name`
    /// sends to each live agent named that the mention reaches.
    fn sends_in(
        &self,
        tx: &Transaction<'_>,
        aid: &str,
        op: &SendsOp,
        touched: &mut Touched,
    ) -> Result<()> {
        let id = ArtifactId::parse(aid)?;
        let sent_before: bool = tx
            .query_row(
                "SELECT sent_to_agent FROM thread_facts WHERE id = ?1",
                params![op.thread_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false);
        let live_page = crate::inbox::is_live_page(tx, aid)?;
        let named = if op.via_page {
            Vec::new()
        } else {
            self.resolve_named_in(tx, &op.ctx, &id, &op.body, live_page)?
                .0
        };
        let at_agent = !op.via_page && clax_core::mentions::mentions_agent(&op.body);
        if at_agent || (sent_before && named.is_empty()) {
            let route = if at_agent {
                crate::approvals::Route::Send
            } else {
                crate::approvals::Route::Join
            };
            self.send_routed_in(
                tx,
                &op.ctx,
                &op.thread_id,
                crate::SendTarget::Thread,
                route,
                false,
                None,
                touched,
            )?;
        }
        if !named.is_empty() {
            self.send_to_named_in(tx, &op.ctx, &op.thread_id, &named, touched)?;
        }
        Ok(())
    }
}
