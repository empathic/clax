//! Hook input as a harness writes it to stdin.

use serde::Deserialize;
use serde_json::{Map, Value};

/// The fields Clax reads from hook stdin; everything else is kept in `rest`.
#[derive(Debug, Default, Deserialize)]
pub struct HookInput {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub hook_event_name: Option<String>,
    pub transcript_path: Option<String>,
    pub stop_hook_active: Option<bool>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl HookInput {
    /// Parses leniently: anything that is not a JSON object of the expected
    /// shape yields the default (all fields absent). Grok Build's and
    /// Antigravity's camelCase keys (`sessionId`, then `conversationId`;
    /// `stopHookActive`; `transcriptPath`; `hookEventName`) fill the fields
    /// whose snake_case key is absent; they are copied after deserialising,
    /// not declared as serde aliases, because Grok sends both spellings of
    /// some keys and an alias would make that a duplicate-field error. When
    /// neither spelling of `stop_hook_active` is present, an
    /// `executionNum` above 0 (Antigravity's Stop after a hook continued
    /// the turn) sets it. The camelCase keys stay in `rest`.
    pub fn parse(stdin: &str) -> HookInput {
        let mut i: HookInput = serde_json::from_str(stdin).unwrap_or_default();
        let s = |i: &HookInput, k: &str| i.rest.get(k).and_then(Value::as_str).map(str::to_string);
        if i.session_id.is_none() {
            i.session_id = s(&i, "sessionId").or_else(|| s(&i, "conversationId"));
        }
        if i.transcript_path.is_none() {
            i.transcript_path = s(&i, "transcriptPath");
        }
        if i.hook_event_name.is_none() {
            i.hook_event_name = s(&i, "hookEventName");
        }
        if i.stop_hook_active.is_none() {
            i.stop_hook_active = i.rest.get("stopHookActive").and_then(Value::as_bool);
        }
        if i.stop_hook_active.is_none()
            && i.rest
                .get("executionNum")
                .and_then(Value::as_i64)
                .is_some_and(|n| n > 0)
        {
            i.stop_hook_active = Some(true);
        }
        i
    }

    /// Why Grok Build's Stop fired: `end_turn` at the end of a turn,
    /// `channel_closed` or `shutdown` at session end. `None` when the input
    /// has no `reason` string.
    pub fn stop_reason(&self) -> Option<&str> {
        self.rest.get("reason").and_then(Value::as_str)
    }

    /// `terminationReason` of Antigravity's Stop. `None` when the input has
    /// no `terminationReason` string.
    pub fn termination_reason(&self) -> Option<&str> {
        self.rest.get("terminationReason").and_then(Value::as_str)
    }

    /// What the harness's Stop input says of work still running in the
    /// background as the turn ends; `None` when it does not say. Claude
    /// Code lists `background_tasks` and Grok Build `backgroundTasks`: any
    /// running one counts but Clax's own listeners, since a subagent
    /// waiting on a command it started is not listed itself, only that
    /// command. Antigravity sends `fullyIdle`
    /// ([`HookInput::antigravity_background_work`]). The opencode plugin
    /// passes its idle hook's `background`, whose every entry is work the
    /// session or a subagent of it still runs.
    pub fn background_work(&self, harness: &str) -> Option<bool> {
        let key = match harness {
            "claude" => "background_tasks",
            "grok" => "backgroundTasks",
            "antigravity" => return self.antigravity_background_work(false, false),
            "opencode" => return Some(!self.rest.get("background")?.as_array()?.is_empty()),
            _ => return None,
        };
        let tasks = self.rest.get(key)?.as_array()?;
        // Grok carries a monitor's command in `description`.
        let listener = |t: &Value| {
            ["command", "description"]
                .iter()
                .any(|k| t[*k].as_str().is_some_and(is_clax_listener))
        };
        Some(
            tasks
                .iter()
                .any(|t| t["status"] == "running" && !listener(t)),
        )
    }

    /// [`HookInput::background_work`] for Antigravity, whose `fullyIdle` is
    /// false for any open background call, Clax's own `wait_for_feedback`
    /// among them: with that wait open and no subagent running, nothing of
    /// a hand-off's is left.
    pub fn antigravity_background_work(
        &self,
        subagents_running: bool,
        wait_open: bool,
    ) -> Option<bool> {
        let idle = self.rest.get("fullyIdle")?.as_bool()?;
        Some(!idle && (subagents_running || !wait_open))
    }

    /// Whether this is Antigravity's envelope, which carries
    /// `conversationId`.
    pub fn is_antigravity_envelope(&self) -> bool {
        self.rest.contains_key("conversationId")
    }

    /// Whether this is Grok Build's envelope, which always carries the
    /// camelCase `hookEventName`; Claude Code and Codex send only
    /// `hook_event_name`. Antigravity's envelope also carries
    /// `hookEventName` and is not Grok's.
    pub fn is_grok_envelope(&self) -> bool {
        self.rest.contains_key("hookEventName") && !self.is_antigravity_envelope()
    }
}

/// Whether a background task's `command` is one of Clax's own listeners:
/// `clax feedback follow`, `clax queue … follow`, and the two commands
/// `queue_consume` gives a session to run itself (`… queue consume …`, and
/// the `tail` of its events file).
fn is_clax_listener(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    let follower = match words.get(1) {
        Some(&"feedback") => words.get(2) == Some(&"follow"),
        Some(&"queue") => words[2..].contains(&"follow"),
        _ => false,
    };
    let consume = words.windows(2).any(|w| w == ["queue", "consume"]);
    let events =
        words.first() == Some(&"tail") && words.last().is_some_and(|w| w.contains("clax-consume-"));
    follower || consume || events
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn background_work_is_what_the_harness_lists_as_running_but_for_clax_listeners() {
        let says = |harness: &str, j: &str| HookInput::parse(j).background_work(harness);
        assert_eq!(says("claude", r#"{"background_tasks":[]}"#), Some(false));
        assert_eq!(
            says(
                "claude",
                r#"{"background_tasks":[{"id":"a","type":"subagent","status":"running","agent_type":"general-purpose"}]}"#
            ),
            Some(true)
        );
        // A subagent waiting on a command it started is not listed; the command is.
        assert_eq!(
            says(
                "claude",
                r#"{"background_tasks":[{"id":"b","type":"shell","status":"running","command":"sleep 25"},{"id":"m","type":"monitor","status":"running","command":"until ! pgrep -q x; do sleep 1; done"}]}"#
            ),
            Some(true)
        );
        for listener in [
            "/Users/b/.cargo/bin/clax feedback follow --agent claude --harness-session h",
            "'/tmp/x/clax' feedback follow --once --agent claude --harness-session h",
            "clax queue --queue q1 follow --agent claude --harness-session h",
            "env -u CLAX_URL CLAX_CHANNEL=agent '/tmp/x/clax' --json queue consume 'q1' --parallel 1 --limit 60 > '/tmp/clax-consume-s-q1.jsonl'",
            "tail -n +1 -F '/tmp/clax-consume-s-q1.jsonl'",
        ] {
            let j = serde_json::json!({"background_tasks": [
                {"id": "f", "type": "monitor", "status": "running", "command": listener}]});
            assert_eq!(says("claude", &j.to_string()), Some(false), "{listener}");
        }
        assert_eq!(
            says(
                "claude",
                r#"{"background_tasks":[{"id":"a","type":"subagent","status":"completed"}]}"#
            ),
            Some(false)
        );
        assert_eq!(says("claude", r#"{"session_id":"s"}"#), None);
        assert_eq!(says("claude", r#"{"background_tasks":"x"}"#), None);
        assert_eq!(says("antigravity", r#"{"fullyIdle":true}"#), Some(false));
        assert_eq!(says("antigravity", r#"{"fullyIdle":false}"#), Some(true));
        assert_eq!(says("antigravity", r#"{"conversationId":"c"}"#), None);
        assert_eq!(
            says("opencode", r#"{"session_id":"s","background":[]}"#),
            Some(false)
        );
        assert_eq!(
            says(
                "opencode",
                r#"{"session_id":"s","background":[{"kind":"shell","sessionID":"s","shellID":"x","command":"make"}]}"#
            ),
            Some(true)
        );
        assert_eq!(says("opencode", r#"{"session_id":"s"}"#), None);
        let agy = |j: &str, subagents, wait| {
            HookInput::parse(j).antigravity_background_work(subagents, wait)
        };
        assert_eq!(agy(r#"{"fullyIdle":false}"#, false, true), Some(false));
        assert_eq!(agy(r#"{"fullyIdle":false}"#, true, true), Some(true));
        assert_eq!(agy(r#"{"fullyIdle":true}"#, true, false), Some(false));
        assert_eq!(
            says(
                "grok",
                r#"{"backgroundTasks":[{"id":"s","type":"subagent","status":"running","agentType":"explore"}]}"#
            ),
            Some(true)
        );
        assert_eq!(
            says(
                "grok",
                r#"{"backgroundTasks":[{"id":"m","type":"monitor","status":"running","description":"clax feedback follow --agent grok --harness-session h"}]}"#
            ),
            Some(false)
        );
        assert_eq!(says("grok", r#"{"sessionId":"s"}"#), None);
        for harness in ["codex", "pi"] {
            assert_eq!(
                says(harness, r#"{"background_tasks":[],"fullyIdle":true}"#),
                None,
                "{harness}"
            );
        }
    }

    #[test]
    fn parses_known_and_extra_fields() {
        let i = HookInput::parse(r#"{"session_id":"s","cwd":"/w","source":"startup"}"#);
        assert_eq!(i.session_id.as_deref(), Some("s"));
        assert_eq!(i.cwd.as_deref(), Some("/w"));
        assert_eq!(i.rest["source"], "startup");
    }

    #[test]
    fn grok_camel_case_keys_fill_the_known_fields() {
        let i = HookInput::parse(
            r#"{"hookEventName":"Stop","sessionId":"g1","cwd":"/w","stopHookActive":true,"transcriptPath":"/t","reason":"end_turn"}"#,
        );
        assert_eq!(i.session_id.as_deref(), Some("g1"));
        assert_eq!(i.stop_hook_active, Some(true));
        assert_eq!(i.transcript_path.as_deref(), Some("/t"));
        assert_eq!(i.hook_event_name.as_deref(), Some("Stop"));
        assert_eq!(i.stop_reason(), Some("end_turn"));
        assert!(i.is_grok_envelope());
    }

    #[test]
    fn both_spellings_together_parse_and_snake_case_wins() {
        let i = HookInput::parse(
            r#"{"session_id":"s","sessionId":"g","stop_hook_active":false,"stopHookActive":true}"#,
        );
        assert_eq!(i.session_id.as_deref(), Some("s"));
        assert_eq!(i.stop_hook_active, Some(false));
    }

    #[test]
    fn claude_and_codex_input_is_not_a_grok_envelope() {
        let i = HookInput::parse(
            r#"{"session_id":"s","hook_event_name":"Stop","stop_hook_active":true}"#,
        );
        assert!(!i.is_grok_envelope());
        assert_eq!(i.stop_reason(), None);
        assert_eq!(i.stop_hook_active, Some(true));
    }

    #[test]
    fn antigravity_keys_fill_the_known_fields() {
        let i = HookInput::parse(
            r#"{"conversationId":"c1","hookEventName":"Stop","cwd":"/w","transcriptPath":"/t.jsonl","executionNum":1,"terminationReason":"NO_TOOL_CALL"}"#,
        );
        assert_eq!(i.session_id.as_deref(), Some("c1"));
        assert_eq!(i.transcript_path.as_deref(), Some("/t.jsonl"));
        assert_eq!(i.stop_hook_active, Some(true));
        assert_eq!(i.termination_reason(), Some("NO_TOOL_CALL"));
        assert!(i.is_antigravity_envelope());
        assert!(!i.is_grok_envelope());
    }

    #[test]
    fn a_first_stop_is_not_stop_hook_active() {
        let i =
            HookInput::parse(r#"{"conversationId":"c1","hookEventName":"Stop","executionNum":0}"#);
        assert_ne!(i.stop_hook_active, Some(true));
    }

    #[test]
    fn bad_input_is_default() {
        assert!(HookInput::parse("{nope").session_id.is_none());
        assert!(HookInput::parse("").session_id.is_none());
        assert!(HookInput::parse("[1]").session_id.is_none());
    }
}
