//! The tools of Antigravity's and opencode's shims. An `agy` process starts
//! one MCP server and shares it between its conversations and their
//! subagents, naming the caller in each `tools/call`'s `_meta`; each root
//! conversation gets a Clax session of its own, and a subagent acts in its
//! root's. opencode starts one per project directory and names the calling
//! opencode session the same way; each opencode session, a subagent's
//! included, gets a Clax session of its own.

use crate::client::DaemonClient;
use crate::shim::Harness;
use crate::tools::ClaxTools;
use clax_core::RegisterSession;
use clax_core::antigravity::{META_CONVERSATION, META_ROOT};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams,
    ProtocolVersion, RequestMetaObject, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Who made a tool call, from its `_meta`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub root: String,
    pub subagent: bool,
}

/// The `_meta` key under which opencode names the calling session.
pub const META_OPENCODE_SESSION: &str = "ai.opencode/sessionID";

/// `None` when no key the harness names holds a non-empty string. Under
/// opencode `root` is [`META_OPENCODE_SESSION`], never a subagent. Under
/// Antigravity `root` is META_ROOT, else META_CONVERSATION; `subagent` when
/// both are present and differ.
pub fn caller(harness: Harness, meta: &RequestMetaObject) -> Option<Caller> {
    let key = |k: &str| {
        meta.get(k)
            .and_then(serde_json::Value::as_str)
            .filter(|v| !v.is_empty())
    };
    if harness == Harness::Opencode {
        return key(META_OPENCODE_SESSION).map(|s| Caller {
            root: s.to_string(),
            subagent: false,
        });
    }
    let (root, conversation) = (key(META_ROOT), key(META_CONVERSATION));
    Some(Caller {
        root: root.or(conversation)?.to_string(),
        subagent: root.zip(conversation).is_some_and(|(r, c)| r != c),
    })
}

/// The tools of one `agy` or opencode process: a Clax session per root
/// conversation or opencode session.
pub struct Conversations {
    harness: Harness,
    template: ClaxTools,
    base: RegisterSession,
    connect: Arc<dyn Fn(RegisterSession) -> DaemonClient + Send + Sync>,
    heartbeat: Duration,
    held: Arc<Mutex<Held>>,
}

#[derive(Default)]
struct Held {
    /// By root conversation ID; `None` holds the calls that name none.
    by_root: BTreeMap<Option<String>, Conversation>,
    /// Set by [`Conversations::end_all`]: no conversation is made after it.
    closed: bool,
}

struct Conversation {
    tools: ClaxTools,
    beat: tokio::task::JoinHandle<()>,
}

impl Conversations {
    /// The tools of each conversation of `harness` are `template`'s, on a
    /// client `connect` makes for `base` with the conversation's root ID as
    /// its harness session ID, heartbeated every `heartbeat`.
    pub fn new(
        harness: Harness,
        template: ClaxTools,
        base: RegisterSession,
        connect: Arc<dyn Fn(RegisterSession) -> DaemonClient + Send + Sync>,
        heartbeat: Duration,
    ) -> Conversations {
        Conversations {
            harness,
            template,
            base,
            connect,
            heartbeat,
            held: Arc::default(),
        }
    }

    /// The tools of `root`'s session (of the session with no harness
    /// session ID for `None`), made and heartbeated on first use; `None`
    /// once [`Conversations::end_all`] or [`Conversations::leave_all`] has
    /// run. Under opencode, a session
    /// that someone else ends (the plugin's `session-end` hook) is dropped
    /// at its next heartbeat, so its next call makes it anew.
    pub fn tools_for(&self, root: Option<&str>) -> Option<ClaxTools> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if held.closed {
            return None;
        }
        let tools = held
            .by_root
            .entry(root.map(str::to_string))
            .or_insert_with(|| {
                let client = (self.connect)(RegisterSession {
                    harness_session_id: root.map(str::to_string),
                    ..self.base.clone()
                });
                let beat = if self.harness == Harness::Opencode {
                    let (client, every) = (client.clone(), self.heartbeat);
                    let (held, root) = (Arc::downgrade(&self.held), root.map(str::to_string));
                    tokio::spawn(async move {
                        crate::shim::beat(client, every, true).await;
                        if let Some(held) = held.upgrade() {
                            held.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .by_root
                                .remove(&root);
                        }
                    })
                } else {
                    tokio::spawn(crate::shim::beat(client.clone(), self.heartbeat, false))
                };
                Conversation {
                    tools: self.template.for_client(client),
                    beat,
                }
            })
            .tools
            .clone();
        Some(tools)
    }

    /// Settles reports and ends every session, each within `within`;
    /// returns the root conversation IDs it held. No conversation is made
    /// after it starts.
    pub async fn end_all(&self, within: Duration) -> Vec<String> {
        let mut ending = tokio::task::JoinSet::new();
        let mut roots = Vec::new();
        for (root, c) in self.close() {
            c.beat.abort();
            roots.extend(root);
            ending.spawn(async move { crate::shim::end(&c.tools, within).await });
        }
        ending.join_all().await;
        roots
    }

    /// Settles reports and stops heartbeating every session, each within
    /// `within`, and leaves the sessions live: the next shim's first call
    /// for one takes it up, and one never called again ends idle. No
    /// conversation is made after it starts.
    pub async fn leave_all(&self, within: Duration) {
        let mut settling = tokio::task::JoinSet::new();
        for (_, c) in self.close() {
            c.beat.abort();
            settling.spawn(async move { crate::shim::settle(&c.tools, within).await });
        }
        settling.join_all().await;
    }

    /// Takes every conversation; none is made from now on.
    fn close(&self) -> BTreeMap<Option<String>, Conversation> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.closed = true;
        std::mem::take(&mut held.by_root)
    }
}

impl ServerHandler for Conversations {
    /// Runs the call with its caller's tools: its root conversation's,
    /// without feedback for a subagent. Once the server is shutting down
    /// ([`Conversations::end_all`]) a call is an error result,
    /// `shutting_down`. A call the client cancels is dropped, its result
    /// never sent.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let who = caller(self.harness, &context.meta)
            .or_else(|| request.meta.as_ref().and_then(|m| caller(self.harness, m)));
        let Some(tools) = self.tools_for(who.as_ref().map(|c| c.root.as_str())) else {
            return Ok(crate::render::error(
                "shutting_down",
                "the Clax MCP server is shutting down",
                serde_json::json!({}),
            )
            .into());
        };
        let tools = match who {
            Some(c) if c.subagent => tools.without_feedback(),
            _ => tools,
        };
        // rmcp only cancels the token; an open wait would otherwise poll on.
        let cancelled = context.ct.clone();
        tokio::select! {
            r = tools.call_tool(request, context) => r,
            () = cancelled.cancelled() => Err(McpError::internal_error("cancelled", None)),
        }
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.template.list_tools(request, context).await
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.template.get_tool(name)
    }

    fn get_info(&self) -> ServerConfig {
        self.template.get_info()
    }

    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        self.template.supported_protocol_versions()
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::antigravity::{META_CONVERSATION, META_ROOT};
    use serde_json::{Value, json};

    fn meta(v: Value) -> RequestMetaObject {
        let Value::Object(m) = v else {
            panic!("meta is an object")
        };
        m.into()
    }

    fn of(v: Value) -> Option<(String, bool)> {
        caller(Harness::Antigravity, &meta(v)).map(|c| (c.root, c.subagent))
    }

    #[test]
    fn an_opencode_call_names_its_session_and_nothing_else_counts() {
        let opencode = |v: Value| caller(Harness::Opencode, &meta(v)).map(|c| (c.root, c.subagent));
        assert_eq!(
            opencode(json!({META_OPENCODE_SESSION: "ses_1", "progressToken": "t"})),
            Some(("ses_1".into(), false))
        );
        assert_eq!(opencode(json!({META_OPENCODE_SESSION: ""})), None);
        assert_eq!(opencode(json!({META_OPENCODE_SESSION: 7})), None);
        assert_eq!(
            opencode(json!({META_ROOT: "r1", META_CONVERSATION: "c1"})),
            None,
            "Antigravity's keys name no opencode caller"
        );
        assert_eq!(of(json!({META_OPENCODE_SESSION: "ses_1"})), None);
    }

    #[test]
    fn a_root_conversation_names_itself_twice() {
        assert_eq!(
            of(json!({META_ROOT: "r1", META_CONVERSATION: "r1", "progressToken": "t"})),
            Some(("r1".into(), false))
        );
    }

    #[test]
    fn a_subagent_names_its_root() {
        assert_eq!(
            of(json!({META_ROOT: "r1", META_CONVERSATION: "s1"})),
            Some(("r1".into(), true))
        );
    }

    #[test]
    fn either_key_alone_is_the_root() {
        assert_eq!(of(json!({META_ROOT: "r1"})), Some(("r1".into(), false)));
        assert_eq!(
            of(json!({META_CONVERSATION: "c1"})),
            Some(("c1".into(), false))
        );
    }

    #[tokio::test]
    async fn no_conversation_is_made_once_all_have_ended() {
        let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let client = || DaemonClient::new("http://127.0.0.1:9".into(), "t".into(), None);
        let connect = {
            let made = made.clone();
            Arc::new(move |_: RegisterSession| {
                made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                client()
            })
        };
        let template = ClaxTools::new(client(), String::new(), None, Default::default());
        let conversations = Conversations::new(
            Harness::Antigravity,
            template,
            RegisterSession::default(),
            connect,
            Duration::from_secs(3600),
        );
        assert!(conversations.tools_for(Some("r1")).is_some());
        assert_eq!(conversations.end_all(Duration::from_secs(5)).await, ["r1"]);

        assert!(conversations.tools_for(Some("r2")).is_none());
        assert_eq!(made.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            conversations.end_all(Duration::from_secs(5)).await,
            Vec::<String>::new()
        );
    }

    #[test]
    fn no_usable_key_is_no_caller() {
        assert_eq!(of(json!({"progressToken": "t"})), None);
        assert_eq!(of(json!({META_ROOT: "", META_CONVERSATION: ""})), None);
        assert_eq!(of(json!({META_ROOT: 1, META_CONVERSATION: null})), None);
        assert_eq!(
            of(json!({META_ROOT: "", META_CONVERSATION: "c1"})),
            Some(("c1".into(), false))
        );
    }
}
