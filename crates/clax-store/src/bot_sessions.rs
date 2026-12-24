//! ClaxBot as the holder of the threads its runs take (migration 79).
//!
//! A run of Clax's `thread` kind takes its threads as any agent takes one:
//! when the run is made, in its transaction, it gets a session of its own
//! ([`bot_session_id`]: `claxbot:<run>`, harness [`BOT_HARNESS`], named
//! [`BOT_NAME`], of the run's person), and each of its open threads is
//! marked sent and gets that session as its owner, displacing a live
//! agent that held it as a send naming another agent does
//! ([`crate::feedback::displace_owner_in`]), recorded as `thread.take`
//! (cause `send`). The thread's viewer comments are delivered to the
//! session at once, read in band (tier `wait`, acknowledged): the run reads
//! its threads whole. A later comment on a thread the session holds goes
//! to it alone ([`crate::feedback::send_in`]) and is delivered the same
//! way. When the run ends (its terminal step commits), its session ends as
//! an agent's does ([`Store::end_in`]): every thread it holds is released,
//! so a thread it left open reads as an agent's that ended.
//!
//! The session is ClaxBot's participant record, not a harness's: no
//! process runs it, so the reaper never ends it; it carries no secret, so
//! nothing calls the API as it; and listings of agents to address or
//! connect (the roster, sessions, `@name`, handoffs, confirmations) leave
//! it out ([`HARNESS_AGENT`]). Its end leaves no `ended` inbox item: the
//! run's own end is its person's news.

use super::Store;
use crate::feedback::displace_owner_in;
use clax_core::audit::AuditCtx;
use clax_core::feedback::Touched;
use clax_core::{Result, new_ulid};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

/// The harness of ClaxBot's sessions.
pub const BOT_HARNESS: &str = "claxbot";

/// The name of ClaxBot's sessions: what a thread's owner says.
pub const BOT_NAME: &str = "ClaxBot";

/// A condition on `sessions` (unaliased) that holds for a harness's own
/// sessions and never for ClaxBot's: what a listing of agents to address,
/// connect or end puts in its `WHERE`.
pub(crate) const HARNESS_AGENT: &str = "harness <> 'claxbot'";

/// The session of run `run`: the owner of the threads it takes, and the
/// session key of its working record.
#[must_use]
pub fn bot_session_id(run: &str) -> String {
    format!("{BOT_HARNESS}:{run}")
}

/// Whether `sid` is a live session of ClaxBot's.
pub(crate) fn is_live_bot_in(c: &Connection, sid: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions
           WHERE id = ?1 AND harness = 'claxbot' AND ended_at IS NULL)",
        params![sid],
        |r| r.get(0),
    )?)
}

/// Delivers thread `tid`'s viewer comments to ClaxBot's session `sid`, in
/// band, at `now`: a row for each comment that has none for `sid`, and
/// every undelivered row of `sid`'s on the thread, read and acknowledged
/// (tier `wait`).
pub(crate) fn deliver_to_bot_in(
    tx: &Transaction<'_>,
    tid: &str,
    sid: &str,
    now: &str,
) -> Result<()> {
    let missing: Vec<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT c.id FROM comments c
              WHERE c.thread_id = ?1 AND c.author_kind = 'viewer'
                AND NOT EXISTS (SELECT 1 FROM feedback f
                                 WHERE f.comment_id = c.id AND f.target_session_id = ?2)
              ORDER BY c.created_at, c.id",
        )?;
        stmt.query_map(params![tid, sid], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    for cid in missing {
        tx.execute(
            "INSERT INTO feedback (id, thread_id, comment_id, target_session_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![new_ulid(), tid, cid, sid, now],
        )?;
    }
    tx.execute(
        "UPDATE feedback SET delivered_at = ?3, delivery_tier = 'wait', acknowledged_at = ?3,
            last_sent_at = ?3, untargeted_at = NULL
          WHERE thread_id = ?1 AND target_session_id = ?2 AND delivered_at IS NULL",
        params![tid, sid, now],
    )?;
    Ok(())
}

impl Store {
    /// Takes each of `thread_ids` that is an open thread of artifact `aid`
    /// for run `run`, in `tx` under `ctx` (see the module documentation),
    /// making the run's session, for `person` (a person key), with the
    /// first; none is made when no thread is taken. Returns what the takes
    /// changed: the threads, and the sessions they displaced.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bot_take_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        run: &str,
        aid: &str,
        person: &str,
        thread_ids: &[String],
        now: &str,
    ) -> Result<Touched> {
        let mut touched = Touched::default();
        let sid = bot_session_id(run);
        let person = (person != clax_core::visibility::OWNER).then_some(person);
        let mut made = false;
        for tid in thread_ids {
            let before: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT status, target_session_id FROM threads WHERE id = ?1 AND artifact_id = ?2",
                    params![tid, aid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((status, owner)) = before else {
                continue;
            };
            if status != "open" {
                continue;
            }
            // The session is made with the first thread it takes.
            if !made {
                tx.execute(
                    "INSERT INTO sessions (id, harness, cwd, started_at, last_seen_at, agent_handle,
                        person, name, name_source)
                     VALUES (?1, ?2, '', ?3, ?3, ?4, ?5, ?6, 'agent')",
                    params![
                        sid,
                        BOT_HARNESS,
                        now,
                        clax_core::new_agent_handle(),
                        person,
                        BOT_NAME
                    ],
                )?;
                made = true;
            }
            if let Some(old) = owner.filter(|o| *o != sid) {
                let live: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND ended_at IS NULL)",
                    params![old],
                    |r| r.get(0),
                )?;
                if live {
                    displace_owner_in(self, tx, ctx, tid, &old, now, &mut touched)?;
                }
            }
            tx.execute(
                "UPDATE threads SET sent_to_agent = 1, target_session_id = ?2 WHERE id = ?1",
                params![tid, sid],
            )?;
            // What waited for any agent is ClaxBot's now.
            crate::feedback::give_untargeted_in(tx, tid, &sid)?;
            deliver_to_bot_in(tx, tid, &sid, now)?;
            self.record_audit(
                tx,
                ctx,
                crate::feedback::take_record(now, aid, tid, &sid, "send"),
            )?;
            touched.threads.insert((aid.to_string(), tid.clone()));
        }
        if made {
            self.agents_pinged();
        }
        Ok(touched)
    }

    /// Ends run `run`'s session, if it has a live one, as an agent's
    /// session ends ([`Store::end_in`], reason `exit`), in `tx` under
    /// `ctx`: the threads it holds are released. Returns the threads it
    /// released.
    pub(crate) fn bot_end_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        run: &str,
        now: &str,
    ) -> Result<Vec<String>> {
        let sid = bot_session_id(run);
        Ok(self
            .end_in(tx, ctx, &sid, now, crate::sessions::EndReason::Exit, None)?
            .map(|c| c.released_threads)
            .unwrap_or_default())
    }

    /// Run `run`'s live session, where its take made one: the participant
    /// its replies and versions are written by, as an agent's are by its
    /// session.
    ///
    /// # Errors
    /// The store's.
    pub fn bot_session(&self, run: &str) -> Result<Option<String>> {
        let sid = bot_session_id(run);
        self.with_read(|c| Ok(is_live_bot_in(c, &sid)?.then_some(sid)))
    }

    /// The live session of ClaxBot's that holds thread `tid`, if one does.
    ///
    /// # Errors
    /// The store's.
    pub fn bot_holder(&self, tid: &str) -> Result<Option<String>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT s.id FROM threads t JOIN sessions s ON s.id = t.target_session_id
                  WHERE t.id = ?1 AND s.harness = 'claxbot' AND s.ended_at IS NULL",
                params![tid],
                |r| r.get(0),
            )
            .optional()?)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::bot_runs::{DriverId, NewRun, RequestKind, Run, StepCommit, StepKind};
    use crate::credits::KeySource;
    use crate::feedback::{SendTarget, TakeFeedback};
    use crate::test_util::{DAEMON, anchor, artifact, session, store};
    use crate::threads::{AUTHOR_VIEWER, NewComment, NewThread};
    use crate::visibility::Visibility;
    use clax_core::ArtifactId;
    use clax_core::audit::Actor;
    use clax_core::feedback::{FeedbackPhase, Tier};
    use clax_core::visibility::OWNER;

    fn bot() -> AuditCtx {
        AuditCtx {
            actor: Actor::Bot {
                on_behalf_of: OWNER.into(),
            },
            ..DAEMON.clone()
        }
    }

    fn thread(st: &Store, aid: &ArtifactId, body: &str) -> String {
        st.create_thread(
            DAEMON,
            aid,
            NewThread {
                author_public_id: None,
                version_n: 1,
                anchor: anchor(),
                author_name: "Alex".into(),
                body: body.into(),
                clip: None,
                via_page: false,
            },
        )
        .unwrap()
        .id
    }

    fn comment(st: &Store, tid: &str, body: &str) {
        st.add_comment(
            DAEMON,
            tid,
            NewComment {
                author_kind: AUTHOR_VIEWER,
                author_name: "Alex".into(),
                author_public_id: None,
                via_session_id: None,
                agent_for: None,
                body: body.into(),
                via_page: false,
            },
        )
        .unwrap();
    }

    fn run_on(st: &Store, aid: &ArtifactId, tids: &[&str]) -> Run {
        st.create_run(
            &bot(),
            NewRun {
                artifact_id: aid.to_string(),
                person: OWNER.into(),
                request: RequestKind::Thread,
                thread_ids: tids.iter().map(|t| t.to_string()).collect(),
                model: "claude-sonnet-5-5".into(),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap()
    }

    /// Commits run `run`'s first step as a `finish`, as its driver does.
    fn finish(st: &Store, run: &Run) {
        let d = DriverId::named("d");
        st.claim_run(&run.id, &d, 60).unwrap().unwrap();
        st.begin_step(&run.id, &d, 1, StepKind::Finish).unwrap();
        st.commit_bot_step(
            &bot(),
            &run.id,
            &d,
            1,
            StepCommit {
                payload: serde_json::json!({}),
                usage: Vec::new(),
                events: Vec::new(),
                draft: Vec::new(),
                reason: None,
                delivered: Vec::new(),
            },
        )
        .unwrap();
    }

    fn take(st: &Store, sid: &str) -> usize {
        st.take_feedback(
            DAEMON,
            &TakeFeedback {
                session_id: sid.into(),
                tier: Tier::Piggyback,
                artifact_id: None,
                include_resends: false,
            },
            "http://h",
            &Visibility::all(),
        )
        .unwrap()
        .items
        .len()
    }

    #[test]
    fn a_run_takes_its_threads_from_a_live_agent_as_a_send_naming_another_does() {
        let (_d, st) = store();
        let a = session(&st, "claude", "a");
        let aid = artifact(&st, None);
        st.ensure_watch(DAEMON, &a, &aid).unwrap();
        let tid = thread(&st, &aid, "round the totals");
        st.send_to(DAEMON, &tid, SendTarget::Everyone).unwrap();
        assert_eq!(take(&st, &a), 1);
        assert_eq!(st.thread_owner(&tid).unwrap().unwrap().session_id, a);
        comment(&st, &tid, "to cents");
        st.send_to_agent(DAEMON, &tid).unwrap();

        let run = run_on(&st, &aid, &[&tid]);
        let sid = bot_session_id(&run.id);
        let owner = st.thread_owner(&tid).unwrap().unwrap();
        assert_eq!(owner.session_id, sid);
        assert_eq!(owner.name.as_deref(), Some(BOT_NAME));
        assert_eq!(owner.person, None, "the owner's run: the owner's agent");
        assert!(owner.live);
        assert!(st.get_thread(&tid).unwrap().unwrap().sent_to_agent);
        assert_eq!(st.bot_holder(&tid).unwrap().as_deref(), Some(sid.as_str()));
        // The agent it was taken from lost its undelivered row, and may
        // neither reply nor resolve while ClaxBot holds it.
        assert_eq!(take(&st, &a), 0);
        assert!(matches!(
            st.check_not_taken(&tid, &a),
            Err(clax_core::CoreError::ThreadTaken { name }) if name == BOT_NAME
        ));
        // ClaxBot has read the thread whole.
        let state = st.feedback_state(&tid, false).unwrap().unwrap();
        assert_eq!(state.state, FeedbackPhase::Acknowledged);
        let take_rec: String = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT body FROM audit_events WHERE kind = 'thread.take' ORDER BY seq DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        let take_rec: serde_json::Value = serde_json::from_str(&take_rec).unwrap();
        assert_eq!(take_rec["session"], sid.as_str());
        assert_eq!(take_rec["cause"], "send");
    }

    #[test]
    fn a_comment_on_a_thread_claxbot_holds_goes_to_it_alone() {
        let (_d, st) = store();
        let a = session(&st, "claude", "a");
        let aid = artifact(&st, None);
        st.ensure_watch(DAEMON, &a, &aid).unwrap();
        let tid = thread(&st, &aid, "round the totals");
        let run = run_on(&st, &aid, &[&tid]);
        let sid = bot_session_id(&run.id);
        comment(&st, &tid, "to cents, please");
        st.send_to_agent(DAEMON, &tid).unwrap();
        assert_eq!(take(&st, &a), 0, "the watcher is sent nothing");
        let rows = st.feedback_rows(&tid).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|f| f.target_session_id.as_deref() == Some(sid.as_str())
                    && f.delivered_at.is_some()),
            "{rows:?}"
        );
        assert_eq!(
            st.feedback_state(&tid, false).unwrap().unwrap().state,
            FeedbackPhase::Acknowledged
        );
    }

    #[test]
    fn its_replies_and_versions_name_it_as_an_agents_name_its_session() {
        let (_d, st) = store();
        let aid = artifact(&st, None);
        let tid = thread(&st, &aid, "round the totals");
        let run = run_on(&st, &aid, &[&tid]);
        let sid = st.bot_session(&run.id).unwrap().expect("the take made one");
        assert_eq!(sid, bot_session_id(&run.id));
        let reply = st
            .add_comment(
                &bot(),
                &tid,
                NewComment {
                    author_kind: crate::threads::AUTHOR_AGENT,
                    author_name: BOT_NAME.into(),
                    author_public_id: None,
                    via_session_id: Some(sid.clone()),
                    agent_for: None,
                    body: "Rounded to cents.".into(),
                    via_page: false,
                },
            )
            .unwrap();
        assert_eq!(reply.via_harness.as_deref(), Some(BOT_HARNESS));
        assert_eq!(reply.agent.map(|a| a.name).as_deref(), Some(BOT_NAME));
        let read = st.get_thread(&tid).unwrap().unwrap();
        let c = read.comments.last().unwrap();
        assert_eq!(c.agent.as_ref().map(|a| a.name.as_str()), Some(BOT_NAME));
        let p = clax_core::publish::validate(
            serde_json::from_value(
                serde_json::json!({"contract": "clax@1.0", "if_version": 1, "addresses": [tid],
                    "files": {"index.html": {"content": "<p>cents</p>", "encoding": "utf8"}}
                }),
            )
            .unwrap(),
        )
        .unwrap()
        .by(clax_core::attribution::Attribution::Owner);
        st.publish_version(&bot(), &aid, p, Some(&sid)).unwrap();
        let v = st.get_version(&aid, 2).unwrap().unwrap();
        assert_eq!(v.agent_harness.as_deref(), Some(BOT_HARNESS));
        assert_eq!(v.agent_name.as_deref(), Some(BOT_NAME));
        // Its run ended: it has no live session to write by.
        finish(&st, &run);
        assert_eq!(st.bot_session(&run.id).unwrap(), None);
    }

    #[test]
    fn its_end_releases_its_threads_as_an_agents_end_does() {
        let (_d, st) = store();
        let a = session(&st, "claude", "a");
        let aid = artifact(&st, None);
        st.ensure_watch(DAEMON, &a, &aid).unwrap();
        let tid = thread(&st, &aid, "round the totals");
        let run = run_on(&st, &aid, &[&tid]);
        let sid = bot_session_id(&run.id);
        finish(&st, &run);
        assert_eq!(st.thread_owner(&tid).unwrap(), None, "released");
        assert_eq!(st.bot_holder(&tid).unwrap(), None);
        assert!(st.get_session(&sid).unwrap().unwrap().ended_at.is_some());
        let release: String = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT body FROM audit_events WHERE kind = 'thread.release'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        let release: serde_json::Value = serde_json::from_str(&release).unwrap();
        assert_eq!(release["session"], sid.as_str());
        assert_eq!(release["reason"], "session_end");
        // What ClaxBot read still reads as read; no `ended` item tells of it.
        assert_eq!(
            st.feedback_state(&tid, false).unwrap().unwrap().state,
            FeedbackPhase::Acknowledged
        );
        let ended: i64 = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM inbox_items WHERE kind = 'ended'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(ended, 0);
        // A later comment is no one's: it goes to the agents here, and is
        // re-sendable, as on a thread whose agent ended.
        comment(&st, &tid, "and the header");
        st.send_to_agent(DAEMON, &tid).unwrap();
        assert_eq!(take(&st, &a), 1);
    }

    #[test]
    fn runs_at_once_share_the_name_and_are_no_agents_to_address() {
        let clock =
            std::sync::Arc::new(clax_core::working::ManualClock::at("2026-09-01T10:00:00Z"));
        let (_d, st) = crate::test_util::store_with_clock(clock.clone());
        let aid = artifact(&st, None);
        let (t1, t2) = (thread(&st, &aid, "one"), thread(&st, &aid, "two"));
        let (r1, r2) = (run_on(&st, &aid, &[&t1]), run_on(&st, &aid, &[&t2]));
        for (tid, run) in [(&t1, &r1), (&t2, &r2)] {
            let owner = st.thread_owner(tid).unwrap().unwrap();
            assert_eq!(owner.session_id, bot_session_id(&run.id));
            assert_eq!(owner.name.as_deref(), Some(BOT_NAME));
            assert!(owner.live);
        }
        assert!(st.list_sessions(false).unwrap().is_empty());
        assert!(st.list_sessions_for(None, true).unwrap().is_empty());
        assert!(st.live_agent_names().unwrap().is_empty());
        assert!(st.roster().unwrap().is_empty());
        assert!(!st.agent_session_live().unwrap());
        let handle = st
            .get_session(&bot_session_id(&r1.id))
            .unwrap()
            .unwrap()
            .agent_handle;
        assert!(st.live_session_by_handle(&handle).unwrap().is_none());
        // No process runs them: the reaper leaves them to their runs, however
        // long those last.
        clock.advance(Store::REMOTE_SESSION_IDLE_SECS as i64 * 10);
        assert_eq!(
            st.sessions_next_idle(std::time::Duration::from_secs(60))
                .unwrap(),
            None
        );
        let reaped = st
            .reap_sessions(std::time::Duration::from_secs(60), &|_| false)
            .unwrap();
        assert!(reaped.ended.is_empty());
        assert!(st.thread_owner(&t1).unwrap().unwrap().live);
        // A person's agent may take the name for itself.
        let a = session(&st, "claude", "a");
        st.set_session_name(DAEMON, &a, BOT_NAME, crate::NameSource::Agent)
            .unwrap();
    }

    #[test]
    fn a_run_of_no_open_thread_makes_no_session() {
        let (_d, st) = store();
        let aid = artifact(&st, None);
        let run = run_on(&st, &aid, &["t-missing"]);
        assert!(st.get_session(&bot_session_id(&run.id)).unwrap().is_none());
        finish(&st, &run);
    }
}
