//! Bounded, viewer-safe Toolpath turn snippets for comment threads (GitHub
//! issue #8).
//!
//! Reads a bounded window of `audit_events` for a thread using the partial
//! index `audit_events_thread_seq`, projecting only allow-listed event kinds and
//! strictly sanitized actor/git fields. Never emits `session_id`,
//! `harness_session_id`, `grant_id`, `install` IDs, `cwd`, `repo_root`,
//! `transcript_path`, `file://` URLs, credentials, non-GitHub remotes, or raw
//! comment/anchor text.

use crate::Store;
use crate::threads::{AUTHOR_AGENT, thread_in};
use crate::toolpath::step_id;
use clax_core::audit::Actor;
use clax_core::gitctx::GitContext;
use clax_core::model::{Comment, Thread};
use clax_core::turn_meta::{TurnMeta, github_commit_url, github_slug, is_valid_commit_sha};
use clax_core::visibility::Author;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::params;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

/// Default maximum steps returned in a turn snippet.
pub const DEFAULT_SNIPPET_LIMIT: usize = 20;

/// Hard upper bound on steps returned in a single turn snippet request.
pub const MAX_SNIPPET_LIMIT: usize = 50;

/// Maximum rows scanned per request to keep snippet queries bounded.
const MAX_SCAN_ROWS: usize = 200;

/// Event kinds included in thread Toolpath snippets.
const ALLOWED_KINDS: [&str; 12] = [
    "thread.open",
    "comment.add",
    "thread.send",
    "thread.take",
    "thread.handoff",
    "thread.addressed",
    "thread.resolve",
    "thread.reopen",
    "working.start",
    "working.stop",
    "version.publish",
    "tool.call",
];

/// Bounded Toolpath turn snippet returned by
/// `GET /api/artifacts/{aid}/threads/{tid}/toolpath`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TurnSnippet {
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<String>,
    pub steps: Vec<SnippetStep>,
    pub truncated: bool,
    pub total: usize,
}

/// One viewer-safe Toolpath step inside a [`TurnSnippet`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SnippetStep {
    /// Toolpath step ID (`e000000000042`).
    pub id: String,
    /// Audit event kind (e.g. `comment.add`, `thread.resolve`, `working.start`).
    pub kind: String,
    /// RFC 3339 timestamp of the event.
    pub timestamp: String,
    /// Safe actor projection without internal IDs.
    pub actor: SnippetActor,
    /// Short, safe human-readable summary of the step.
    pub summary: String,
    /// Sanitized git turn metadata for this step, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnMeta>,
    /// Toolpath references (e.g. strictly validated GitHub `at-revision`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<SnippetRef>,
    /// Authors of the underlying event, for `Vis::filter_turn_snippet`; never
    /// serialized.
    #[serde(skip)]
    pub authors: Vec<Author>,
}

/// Viewer-safe actor summary: never carries `session_id`,
/// `harness_session_id`, `grant_id`, `public_id`, or `install` IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SnippetActor {
    /// One of `"agent"`, `"human"`, `"bot"`, or `"system"`.
    pub kind: &'static str,
    /// Safe display label (for example `"Claude Code"`, `"Owner"`, `"Reviewer"`).
    pub label: String,
    /// Normalized harness name for agent actors (e.g. `"claude"`, `"codex"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
}

/// A viewer-safe Toolpath reference attached to a step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SnippetRef {
    /// Relationship name (e.g. `"at-revision"`).
    pub rel: &'static str,
    /// Canonical Toolpath reference string (e.g. `git:github:<owner>/<repo>@<sha>`).
    pub href: String,
    /// Strictly validated GitHub URL (`https://github.com/<owner>/<repo>/commit/<sha>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Store {
    /// Reads a bounded Toolpath turn snippet for thread `tid` on artifact `aid`,
    /// optionally anchored at `comment_id` and bounded to at most `limit` steps
    /// (clamped to `1..=MAX_SNIPPET_LIMIT`).
    ///
    /// # Errors
    /// `CoreError::NotFound` if the artifact, thread, or `comment_id` does not
    /// exist or does not belong to `aid`/`tid`.
    pub fn thread_toolpath_snippet(
        &self,
        aid: &ArtifactId,
        tid: &str,
        comment_id: Option<&str>,
        limit: usize,
    ) -> Result<TurnSnippet> {
        let limit = limit.clamp(1, MAX_SNIPPET_LIMIT);
        self.with_read(|c| {
            let thread = thread_in(c, tid)?.ok_or(CoreError::NotFound)?;
            if thread.artifact_id != aid.as_str() {
                return Err(CoreError::NotFound);
            }

            let upper_seq: Option<i64> = if let Some(cid) = comment_id {
                let comment = thread
                    .comments
                    .iter()
                    .find(|cm| cm.id == cid)
                    .ok_or(CoreError::NotFound)?;
                match comment.audit_seq {
                    Some(seq) => Some(seq),
                    None => find_comment_audit_seq(c, tid, cid)?,
                }
            } else {
                None
            };

            let comment_turns: HashMap<&str, (&Comment, Option<&TurnMeta>)> = thread
                .comments
                .iter()
                .map(|cm| (cm.id.as_str(), (cm, cm.turn.as_ref())))
                .collect();

            let mut stmt = c.prepare_cached(
                "SELECT seq, at, kind, actor, body
                 FROM audit_events
                 WHERE thread_id = ?1
                   AND (?2 IS NULL OR seq <= ?2)
                 ORDER BY seq DESC
                 LIMIT ?3",
            )?;

            let mut rows = stmt.query(params![tid, upper_seq, (MAX_SCAN_ROWS + 1) as i64])?;
            let mut matched: Vec<SnippetStep> = Vec::new();
            let mut total: usize = 0;
            let mut hit_scan_cap = false;
            let mut scanned: usize = 0;

            while let Some(r) = rows.next()? {
                scanned += 1;
                if scanned > MAX_SCAN_ROWS {
                    hit_scan_cap = true;
                    break;
                }
                let seq: i64 = r.get(0)?;
                let at: String = r.get(1)?;
                let kind: String = r.get(2)?;
                if !ALLOWED_KINDS.contains(&kind.as_str()) {
                    continue;
                }
                let actor_raw: String = r.get(3)?;
                let body_raw: String = r.get(4)?;

                total += 1;
                if matched.len() < limit {
                    let step = project_step(
                        seq,
                        at,
                        kind,
                        &actor_raw,
                        &body_raw,
                        &thread,
                        &comment_turns,
                    );
                    matched.push(step);
                }
            }

            matched.reverse();
            let truncated = hit_scan_cap || total > matched.len();
            Ok(TurnSnippet {
                thread_id: tid.to_string(),
                comment_id: comment_id.map(str::to_string),
                steps: matched,
                truncated,
                total,
            })
        })
    }
}

/// Fallback lookup for pre-migration comments whose `comments.audit_seq` is
/// `NULL`: scans a bounded window of `comment.add` rows for thread `tid` to
/// find the matching `comment_id`.
fn find_comment_audit_seq(c: &rusqlite::Connection, tid: &str, cid: &str) -> Result<Option<i64>> {
    let mut stmt = c.prepare_cached(
        "SELECT seq, body FROM audit_events
         WHERE thread_id = ?1 AND kind = 'comment.add'
         ORDER BY seq DESC
         LIMIT 500",
    )?;
    let mut rows = stmt.query(params![tid])?;
    while let Some(r) = rows.next()? {
        let seq: i64 = r.get(0)?;
        let body_raw: String = r.get(1)?;
        if let Ok(v) = serde_json::from_str::<Value>(&body_raw)
            && v.get("comment_id").and_then(Value::as_str) == Some(cid)
        {
            return Ok(Some(seq));
        }
    }
    Ok(None)
}

/// Projects one `audit_events` row into a viewer-safe [`SnippetStep`].
fn project_step(
    seq: i64,
    timestamp: String,
    kind: String,
    actor_raw: &str,
    body_raw: &str,
    thread: &Thread,
    comment_turns: &HashMap<&str, (&Comment, Option<&TurnMeta>)>,
) -> SnippetStep {
    let parsed_actor = serde_json::from_str::<Actor>(actor_raw).ok();
    let body = serde_json::from_str::<Value>(body_raw).unwrap_or(Value::Null);

    let (actor, mut authors) = match &parsed_actor {
        Some(a) => (project_actor(a), authors_of_actor(a)),
        None => (
            SnippetActor {
                kind: "system",
                label: "Clax".into(),
                harness: None,
            },
            Vec::new(),
        ),
    };

    // For `comment.add`, include the comment's exact visibility authors (covers
    // `via_page` co-authors and mirrored remote authors too).
    let mut fallback_turn: Option<TurnMeta> = None;
    if kind == "comment.add"
        && let Some(cid) = body.get("comment_id").and_then(Value::as_str)
        && let Some((cm, stored_turn)) = comment_turns.get(cid)
    {
        authors = clax_core::visibility::authors_of_comment(cm);
        fallback_turn = (*stored_turn).cloned();
    } else if kind == "thread.resolve" {
        if let Some(by) = thread.resolved_by.as_deref() {
            let resolve_authors = clax_core::visibility::authors_of_resolved_by(
                by,
                thread.resolved_by_person.as_deref(),
            );
            if !resolve_authors.is_empty() {
                authors = resolve_authors;
            }
        }
        fallback_turn = thread.resolved_turn.clone();
    }

    let git_turn = body
        .get("git")
        .and_then(|g| serde_json::from_value::<GitContext>(g.clone()).ok())
        .and_then(|g| TurnMeta::from_git_context(&g));
    let turn = git_turn.or(fallback_turn).and_then(TurnMeta::sanitize);
    let refs = turn_refs(turn.as_ref());
    let summary = summarize_step(&kind, &body);

    SnippetStep {
        id: step_id(seq),
        kind,
        timestamp,
        actor,
        summary,
        turn,
        refs,
        authors,
    }
}

/// Projects an [`Actor`] to a safe [`SnippetActor`] without exposing session
/// IDs, harness session IDs, grant IDs, or public IDs.
fn project_actor(actor: &Actor) -> SnippetActor {
    match actor {
        Actor::Agent(a) => {
            let harness = a
                .harness
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_string);
            let label = match harness.as_deref() {
                Some(h) => harness_label(h).to_string(),
                None => "Agent".to_string(),
            };
            SnippetActor {
                kind: "agent",
                label,
                harness,
            }
        }
        Actor::Owner { .. } => SnippetActor {
            kind: "human",
            label: "Owner".into(),
            harness: None,
        },
        Actor::Viewer { display_name, .. } => SnippetActor {
            kind: "human",
            label: clean_actor_label(display_name.as_deref()).unwrap_or_else(|| "Reviewer".into()),
            harness: None,
        },
        Actor::Anonymous => SnippetActor {
            kind: "human",
            label: "Visitor".into(),
            harness: None,
        },
        Actor::Bot { .. } => SnippetActor {
            kind: "bot",
            label: "ClaxBot".into(),
            harness: None,
        },
        Actor::Reporter { .. } => SnippetActor {
            kind: "human",
            label: "Reporter".into(),
            harness: None,
        },
        Actor::Client { .. } | Actor::Service { .. } | Actor::FixTicket { .. } => SnippetActor {
            kind: "system",
            label: "Integration".into(),
            harness: None,
        },
        Actor::System { .. } => SnippetActor {
            kind: "system",
            label: "Clax".into(),
            harness: None,
        },
    }
}

fn harness_label(harness: &str) -> &str {
    match harness {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "pi" => "Pi",
        "grok" => "Grok",
        "antigravity" => "Antigravity",
        "by-hand" => "CLI",
        other => other,
    }
}

fn clean_actor_label(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !clax_core::text::is_format_char(*c))
        .take(64)
        .collect();
    let s = cleaned.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn authors_of_actor(actor: &Actor) -> Vec<Author> {
    match actor {
        Actor::Owner { .. } => vec![Author::Owner],
        Actor::Agent(a) => vec![Author::of_token(a.person.as_deref())],
        Actor::Viewer { public_id, .. } => vec![Author::of_viewer(Some(public_id))],
        Actor::Bot { on_behalf_of } => {
            if on_behalf_of == clax_core::visibility::OWNER {
                vec![Author::Owner]
            } else {
                vec![Author::of_viewer(Some(on_behalf_of))]
            }
        }
        Actor::System { .. } => Vec::new(),
        Actor::Anonymous
        | Actor::Client { .. }
        | Actor::Reporter { .. }
        | Actor::Service { .. }
        | Actor::FixTicket { .. } => vec![Author::Unconnected],
    }
}

/// Builds viewer-safe Toolpath `refs` (currently strictly validated GitHub
/// `at-revision` refs) from sanitized [`TurnMeta`].
fn turn_refs(turn: Option<&TurnMeta>) -> Vec<SnippetRef> {
    let Some(t) = turn else {
        return Vec::new();
    };
    let (Some(repo_url), Some(sha)) = (t.repo_url.as_deref(), t.commit.as_deref()) else {
        return Vec::new();
    };
    if !is_valid_commit_sha(sha) {
        return Vec::new();
    }
    let Some(slug) = github_slug(repo_url) else {
        return Vec::new();
    };
    let url = github_commit_url(&slug, sha);
    vec![SnippetRef {
        rel: "at-revision",
        href: format!("git:github:{slug}@{sha}"),
        url,
    }]
}

/// Safe, fixed-vocabulary step summary (never echoes comment text, anchor
/// quotes, paths, or secret identifiers).
fn summarize_step(kind: &str, body: &Value) -> String {
    match kind {
        "thread.open" => "Opened thread".into(),
        "comment.add" => {
            if body.get("author_kind").and_then(Value::as_str) == Some(AUTHOR_AGENT) {
                "Posted agent reply".into()
            } else {
                "Posted comment".into()
            }
        }
        "thread.send" => "Sent thread to agent".into(),
        "thread.take" => "Agent took thread".into(),
        "thread.handoff" => "Handed off thread".into(),
        "thread.addressed" => match body.get("version_n").and_then(Value::as_u64) {
            Some(v) => format!("Addressed in version {v}"),
            None => "Addressed thread".into(),
        },
        "thread.resolve" => match body.get("addressed_version").and_then(Value::as_u64) {
            Some(v) => format!("Resolved thread (v{v})"),
            None => "Resolved thread".into(),
        },
        "thread.reopen" => "Reopened thread".into(),
        "working.start" => "Started working".into(),
        "working.stop" => "Stopped working".into(),
        "version.publish" => match body.get("version_n").and_then(Value::as_u64) {
            Some(v) => format!("Published version {v}"),
            None => "Published version".into(),
        },
        "tool.call" => {
            let tool = body
                .get("tool")
                .and_then(Value::as_str)
                .map(|s| {
                    s.chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-' | '.'))
                        .take(48)
                        .collect::<String>()
                })
                .filter(|s| !s.is_empty());
            match tool {
                Some(t) => format!("Called tool {t}"),
                None => "Called tool".into(),
            }
        }
        _ => "Recorded step".into(),
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::{anchor, artifact, session, store};
    use crate::threads::{AUTHOR_AGENT, NewComment, NewThread};
    use clax_core::audit::{Actor, AgentActor, AuditCtx, Via};
    use clax_core::gitctx::{GitContext, GitField};

    const SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";

    #[test]
    fn snippet_projects_steps_redacts_internal_ids_and_respects_bounds() {
        let (_d, st) = store();
        let sid = session(&st, "claude", "h-secret-session-99");
        let aid = artifact(&st, Some(&sid));
        let owner_ctx = AuditCtx::DAEMON;

        let t = st
            .create_thread(
                &owner_ctx,
                &aid,
                NewThread {
                    version_n: 1,
                    anchor: anchor(),
                    author_name: "Owner".into(),
                    author_public_id: None,
                    body: "SENSITIVE-COMMENT-BODY-SHOULD-NOT-LEAK".into(),
                    clip: None,
                    via_page: false,
                },
            )
            .unwrap();
        st.send_to(&owner_ctx, &t.id, crate::SendTarget::Thread)
            .unwrap();

        let git = GitContext {
            repo_root: "/Users/alice/private/clax".into(),
            remote: Some("origin".into()),
            remote_url: Some("https://github.com/empathic/clax.git".into()),
            branch: Some("fix/ws-11".into()),
            head: Some(SHA.into()),
            dirty: true,
            diff_sha256: None,
            diff_bytes: None,
            diff_truncated: false,
            diff_unavailable: false,
            untracked: 0,
            captured_at: "2026-12-07T00:00:00Z".into(),
        };
        let agent_ctx = AuditCtx {
            actor: Actor::Agent(AgentActor {
                session_id: Some(sid.clone()),
                harness: Some("claude".into()),
                harness_session_id: Some("h-secret-session-99".into()),
                agent_handle: Some("clax-agent".into()),
                grant_id: Some("gr_secret_grant_77".into()),
                person: None,
                channel: Some(Via::Mcp),
                transcript_path: Some("/Users/alice/.claude/transcript.jsonl".into()),
            }),
            via: Via::Mcp,
            git: GitField::Ok(git.clone()),
            call: None,
        };
        let meta = TurnMeta::from_git_context(&git);
        let (reply, _) = st
            .add_agent_reply_keyed_with_turn(
                &agent_ctx,
                &t.id,
                NewComment {
                    author_kind: AUTHOR_AGENT,
                    author_name: "claude".into(),
                    author_public_id: None,
                    via_session_id: Some(sid.clone()),
                    body: "AGENT-SECRET-REPLY-TEXT".into(),
                    via_page: false,
                },
                None,
                None,
                meta,
            )
            .unwrap();
        let reply = reply.made();
        assert!(reply.audit_seq.is_some());

        let snippet = st
            .thread_toolpath_snippet(&aid, &t.id, Some(&reply.id), 20)
            .unwrap();
        assert_eq!(snippet.thread_id, t.id);
        assert_eq!(snippet.comment_id.as_deref(), Some(reply.id.as_str()));
        assert!(!snippet.truncated);
        assert!(snippet.steps.len() >= 3);

        // Verify chronological ordering of step IDs.
        let ids: Vec<&str> = snippet.steps.iter().map(|s| s.id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);

        // Verify no sensitive identifiers or raw bodies appear anywhere in JSON.
        let json_str = serde_json::to_string(&snippet).unwrap();
        for forbidden in [
            sid.as_str(),
            "h-secret-session-99",
            "gr_secret_grant_77",
            "/Users/alice",
            "transcript.jsonl",
            "SENSITIVE-COMMENT-BODY-SHOULD-NOT-LEAK",
            "AGENT-SECRET-REPLY-TEXT",
            st.install_id().unwrap().as_str(),
        ] {
            assert!(
                !json_str.contains(forbidden),
                "snippet must never leak {forbidden:?}: {json_str}"
            );
        }

        // Verify the agent reply step carries sanitized TurnMeta and GitHub at-revision ref.
        let reply_step = snippet.steps.last().unwrap();
        assert_eq!(reply_step.kind, "comment.add");
        assert_eq!(reply_step.actor.kind, "agent");
        assert_eq!(reply_step.actor.label, "Claude Code");
        assert_eq!(reply_step.actor.harness.as_deref(), Some("claude"));
        assert_eq!(
            reply_step.turn.as_ref().and_then(|m| m.repo.as_deref()),
            Some("empathic/clax")
        );
        assert_eq!(reply_step.refs.len(), 1);
        assert_eq!(reply_step.refs[0].rel, "at-revision");
        assert_eq!(
            reply_step.refs[0].href,
            format!("git:github:empathic/clax@{SHA}")
        );
        assert_eq!(
            reply_step.refs[0].url.as_deref(),
            Some(
                "https://github.com/empathic/clax/commit/abcdef0123456789abcdef0123456789abcdef01"
            )
        );

        // Verify limit truncation works cleanly.
        let small = st.thread_toolpath_snippet(&aid, &t.id, None, 2).unwrap();
        assert_eq!(small.steps.len(), 2);
        assert!(small.truncated);
        assert!(small.total >= 3);

        // Wrong artifact or unknown comment ID yields NotFound.
        let other = artifact(&st, None);
        assert!(matches!(
            st.thread_toolpath_snippet(&other, &t.id, None, 20),
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            st.thread_toolpath_snippet(&aid, &t.id, Some("01MISSING00000000000000000"), 20),
            Err(CoreError::NotFound)
        ));
    }

    #[test]
    fn snippet_falls_back_when_comment_audit_seq_is_null() {
        let (_d, st) = store();
        let sid = session(&st, "codex", "h2");
        let aid = artifact(&st, Some(&sid));
        let t = st
            .create_thread(
                &AuditCtx::DAEMON,
                &aid,
                NewThread {
                    version_n: 1,
                    anchor: anchor(),
                    author_name: "Owner".into(),
                    author_public_id: None,
                    body: "hello".into(),
                    clip: None,
                    via_page: false,
                },
            )
            .unwrap();
        let first_cid = t.comments[0].id.clone();
        // Simulate a pre-migration comment with NULL audit_seq.
        st.with_write(|c| {
            c.execute(
                "UPDATE comments SET audit_seq = NULL WHERE id = ?1",
                params![first_cid],
            )?;
            Ok(())
        })
        .unwrap();

        let snippet = st
            .thread_toolpath_snippet(&aid, &t.id, Some(&first_cid), 20)
            .unwrap();
        assert!(!snippet.steps.is_empty());
        assert_eq!(snippet.steps.last().unwrap().kind, "comment.add");
    }
}
