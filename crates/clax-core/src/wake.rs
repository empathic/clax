//! How a comment sent to an agent session wakes it while it is idle: the
//! `wake` block of the `watch` result, the Stop hook's nudge and the
//! SessionStart line all read the session's `push` (as `status` reports
//! it) through [`block`], so they say the same thing.
//!
//! Without a wake path, a comment waits for the agent's next clax tool
//! call, the end of its turn, the person's next message, or
//! `wait_for_feedback`; an idle session gets none of those by itself.

use serde_json::{Value, json};

/// `s` as one single-quoted shell word.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `clax feedback follow` of harness session `hs` under `harness`, with
/// `bin` (the clax binary) and `hs` each one shell word; `once` adds
/// `--once`, which exits after the first comment.
pub fn follow_command(bin: &str, harness: &str, hs: &str, once: bool) -> String {
    format!(
        "{} feedback follow{} --agent {} --harness-session {}",
        shell_quote(bin),
        if once { " --once" } else { "" },
        harness,
        shell_quote(hs)
    )
}

/// The first Claude Code whose `asyncRewake` hooks Clax relies on: a hook
/// that runs in the background and wakes the idle session when it exits
/// with code 2, without the wake loop 2.1.333 fixed.
pub const CLAUDE_REWAKE_MIN: [u32; 3] = [2, 1, 333];

/// The Claude Code version in an `AI_AGENT` value
/// (`claude-code_2-1-351_harness`), which Claude Code sets for the hooks
/// and MCP servers it starts.
fn claude_code_version(ai_agent: &str) -> Option<[u32; 3]> {
    let mut parts = ai_agent.strip_prefix("claude-code_")?.split('_');
    let mut numbers = parts.next()?.split('-').map(str::parse::<u32>);
    let v = [
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
    ];
    numbers.next().is_none().then_some(v)
}

/// Whether the process with environment `env` was started by a Claude Code
/// that runs the Clax plugin's follower Stop hook in the background
/// (`clax hook --agent claude follow`, an `asyncRewake` hook): one from
/// [`CLAUDE_REWAKE_MIN`] on, running a plugin (`CLAUDE_PLUGIN_ROOT`). An
/// older Claude Code ignores `asyncRewake` and would wait for the hook, so
/// the follower exits at once there, and when the version cannot be read.
pub fn claude_rewakes(env: impl Fn(&str) -> Option<String>) -> bool {
    env("CLAUDE_PLUGIN_ROOT").is_some_and(|v| !v.is_empty())
        && env("AI_AGENT")
            .and_then(|v| claude_code_version(&v))
            .is_some_and(|v| v >= CLAUDE_REWAKE_MIN)
}

/// `push` of a Claude Code session whose plugin's Stop hook follows it
/// ([`claude_rewakes`]) and that was not launched with the Clax channel:
/// tier `hook`, available whether or not the follower is connected now (it
/// starts at the end of each turn).
pub fn hook_push() -> Value {
    json!({"tier": "hook", "available": true, "reason": null})
}

/// What the agent does when nothing wakes it and nothing it can start
/// would.
const TELL_THE_PERSON: &str = "Nothing can wake this session while it is idle. Tell the person \
that their comments reach you only when you next act (your next clax tool call, the end of a \
turn, or their next message); while they comment, call wait_for_feedback in a loop instead of \
ending your turn.";

/// Why a channel's wake is not sure: Claude Code tells a server neither
/// whether it registered it as a channel nor whether it accepted an event.
const CHANNEL_UNSURE: &str = "Claude Code was launched with the Clax channel, but it does not \
tell Clax whether it registered it: organization policy (channelsEnabled), the --channels \
allowlist or the sign-in method can refuse it, and then it drops each notice silently";

/// What the person is told, once, about a channel that may have been
/// refused: only they saw Claude Code's startup screen.
pub const CHANNEL_ASK: &str = "If Claude Code said the Clax channel was blocked when it \
started, relaunch without the channel flag so I can be woken.";

/// What to do about a channel that may have been refused.
const CHANNEL_DO: &str = "Start nothing: a comment sent to you should wake this session through \
the Clax channel, but Claude Code does not confirm the channel loaded. Tell the person once, in \
chat: \"If Claude Code said the Clax channel was blocked when it started, relaunch without the \
channel flag so I can be woken.\" Then end your turn when you are done.";

/// Whether a comment wakes an idle session with push `push` (as `status`
/// reports it: the daemon's, refined by the shim), by which path, and what
/// the agent does about it. `bin` is the clax binary a follower runs and
/// `hs` the harness's own session ID, when known. The block:
///
/// - `when_idle`: whether a comment wakes the idle session now.
/// - `via`: `channel` (Claude Code channel), `follower` (a `clax feedback
///   follow` is connected), `queue` (Codex's `codex queue`), `inject` (the
///   Pi extension), `monitor` (Grok's monitor running the follower),
///   `wait` (Antigravity's open `wait_for_feedback` call), `plugin` (the
///   follower the Clax plugin for opencode runs) or `hook` (the follower
///   the Clax plugin's Stop hook runs under Claude Code); null when nothing
///   wakes it.
/// - `follow_command`: the background command that would wake it, when one
///   would. Under Claude Code it exits after the first comment (`--once`).
/// - `sure`: false when Clax cannot tell whether the path works (a
///   channel Claude Code may have refused); `reason` then says why.
/// - `reason`: why it is not woken, when it is not.
/// - `do`: one plain instruction.
pub fn block(harness: &str, push: &Value, bin: &str, hs: Option<&str>) -> Value {
    let available = push["available"].as_bool().unwrap_or(false);
    if available {
        let via = match push["tier"].as_str() {
            Some("channel") => "channel",
            Some("queue") => "queue",
            Some("inject") => "inject",
            Some("monitor") => "monitor",
            Some("wait") if harness == crate::antigravity::HARNESS => "wait",
            Some("plugin") => "plugin",
            Some("hook") => "hook",
            _ => "follower",
        };
        let how = match via {
            "channel" => "through the Clax channel",
            "queue" => "through codex queue",
            "inject" => "through the Clax Pi extension",
            "monitor" => "through the follower your monitor runs",
            "wait" => "by finishing your open wait_for_feedback call",
            "plugin" => "through the Clax plugin for opencode",
            "hook" => "through the follower the Clax plugin's Stop hook runs",
            _ => "through the clax feedback follow already running",
        };
        if via == "channel" {
            return json!({
                "when_idle": true,
                "via": via,
                "sure": false,
                "reason": CHANNEL_UNSURE,
                "do": CHANNEL_DO,
            });
        }
        return json!({
            "when_idle": true,
            "via": via,
            "sure": true,
            "do": format!("Start nothing: a comment sent to you wakes this session {how}. End your turn when you are done."),
        });
    }
    let reason = push["reason"].clone();
    let mut out = json!({"when_idle": false, "via": null, "sure": true, "reason": reason});
    match (harness, hs) {
        ("claude", Some(hs)) => {
            out["follow_command"] = json!(follow_command(bin, "claude", hs, true));
            out["do"] = json!(
                "A comment will not wake this session while it is idle. Run follow_command now \
with the Bash tool and run_in_background: true: it exits when a comment arrives, which wakes you, \
and its output is the comment notice. Run it again after each comment. Keep exactly one running; \
if you already started one this turn, start nothing."
            );
        }
        ("grok", Some(hs)) => {
            out["follow_command"] = json!(follow_command(bin, "grok", hs, false));
            out["do"] = json!(
                "A comment will not wake this session while it is idle. Start follow_command now \
with Grok's monitor tool (persistent: true), exactly as given: each line it prints is a comment \
notice that wakes you. Keep exactly one running."
            );
        }
        ("opencode", _) => {
            out["do"] = json!(
                "Start nothing: the Clax plugin for opencode starts following this session after \
its first clax tool call, and a comment sent to you then wakes it. End your turn when you are done."
            );
        }
        ("antigravity", _) => {
            out["do"] = json!(
                "A comment will not wake this conversation while it is idle. Call wait_for_feedback \
with no timeout_s now; it runs in the background. Keep exactly one open, then end your turn."
            );
        }
        ("codex", _) if push["other_machine"] == true => {
            out["do"] = json!(
                "Nothing can wake this session while it is idle. Tell the person: \"Codex can't be \
woken here; it runs on another machine than Clax, whose codex queue cannot reach it. Your \
comments reach me only when I next act.\" While they comment, call wait_for_feedback in a loop \
instead of ending your turn."
            );
        }
        ("codex", _) => {
            let why = push["reason"]
                .as_str()
                .unwrap_or("the Clax daemon cannot run codex queue");
            out["do"] = json!(format!(
                "Nothing can wake this session while it is idle ({why}). Tell the person: \
\"Codex can't be woken here; running `codex queue` to wake it needs `codex` on the Clax \
daemon's PATH (or CLAX_CODEX_BIN naming it) and a daemon restart. Until then your comments reach me only when I \
next act.\" While they comment, call wait_for_feedback in a loop instead of ending your turn."
            ));
        }
        _ => out["do"] = json!(TELL_THE_PERSON),
    }
    out
}

/// One line for the start of a session: whether comments wake it while
/// idle, from [`block`].
pub fn session_line(wake: &Value) -> String {
    if wake["when_idle"] == true && wake["sure"] == false {
        return format!(
            "Push: probably available in this session (via {}): {}. {}",
            wake["via"].as_str().unwrap_or("push"),
            wake["reason"].as_str().unwrap_or_default(),
            wake["do"].as_str().unwrap_or_default()
        );
    }
    if wake["when_idle"] == true {
        return format!(
            "Push: available in this session (via {}); a comment sent to you wakes it while idle.",
            wake["via"].as_str().unwrap_or("push")
        );
    }
    match wake["follow_command"].as_str() {
        Some(cmd) => format!(
            "Push: unavailable in this session; a comment sent to you will not wake it while idle. \
After you publish or watch, start `{cmd}` in the background to be woken; the `watch` result's \
`wake` says how."
        ),
        None => format!("Push: unavailable in this session. {TELL_THE_PERSON}"),
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn each_available_tier_names_its_path_and_starts_nothing() {
        for (tier, via) in [
            ("channel", "channel"),
            ("follow", "follower"),
            ("notice", "follower"),
            ("queue", "queue"),
            ("inject", "inject"),
            ("monitor", "monitor"),
            ("hook", "hook"),
        ] {
            let w = block(
                "claude",
                &json!({"tier": tier, "available": true}),
                "/b",
                Some("h"),
            );
            assert_eq!(w["when_idle"], true, "{tier}");
            assert_eq!(w["via"], via, "{tier}");
            assert!(w.get("follow_command").is_none(), "{tier}");
            assert!(
                w["do"].as_str().unwrap().starts_with("Start nothing"),
                "{w}"
            );
        }
    }

    #[test]
    fn a_channel_is_unsure_and_every_other_path_is_sure() {
        let w = block(
            "claude",
            &json!({"tier": "channel", "available": true}),
            "/b",
            Some("h"),
        );
        assert_eq!(
            (&w["when_idle"], &w["sure"]),
            (&json!(true), &json!(false)),
            "{w}"
        );
        let d = w["do"].as_str().unwrap();
        assert!(d.contains("Tell the person once, in chat"), "{d}");
        assert!(d.contains(CHANNEL_ASK), "{d}");
        assert!(
            !d.contains("startup screen"),
            "the agent cannot see it: {d}"
        );
        assert!(
            session_line(&w).starts_with("Push: probably available"),
            "{}",
            session_line(&w)
        );
        for tier in ["follow", "notice", "queue", "inject", "monitor"] {
            let w = block(
                "claude",
                &json!({"tier": tier, "available": true}),
                "/b",
                Some("h"),
            );
            assert_eq!(w["sure"], true, "{tier}");
        }
        let off = block("claude", &json!({"available": false}), "/b", Some("h"));
        assert_eq!(off["sure"], true);
    }

    #[test]
    fn claude_without_push_is_told_to_run_the_follower_in_the_background() {
        let w = block(
            "claude",
            &json!({"tier": null, "available": false, "reason": "r"}),
            "/b dir/clax",
            Some("6b1f'0c"),
        );
        assert_eq!(w["when_idle"], false);
        assert_eq!(w["via"], Value::Null);
        assert_eq!(w["reason"], "r");
        assert_eq!(
            w["follow_command"],
            "'/b dir/clax' feedback follow --once --agent claude --harness-session '6b1f'\\''0c'"
        );
        assert!(w.get("follow_once_command").is_none(), "{w}");
        let d = w["do"].as_str().unwrap();
        assert!(
            d.contains("run_in_background") && !d.contains("Monitor"),
            "{d}"
        );
        assert!(
            !session_line(&w).contains("Monitor"),
            "{}",
            session_line(&w)
        );
    }

    #[test]
    fn the_stop_hooks_follower_wakes_a_claude_session_that_starts_nothing() {
        let w = block("claude", &hook_push(), "/b", Some("h"));
        assert_eq!(
            (&w["when_idle"], &w["via"], &w["sure"]),
            (&json!(true), &json!("hook"), &json!(true))
        );
        assert_eq!(
            w["do"],
            "Start nothing: a comment sent to you wakes this session through the follower the \
Clax plugin's Stop hook runs. End your turn when you are done."
        );
        assert_eq!(
            session_line(&w),
            "Push: available in this session (via hook); a comment sent to you wakes it while idle."
        );
    }

    #[test]
    fn claude_rewakes_from_the_first_version_with_the_hook_and_only_in_a_plugin() {
        let env = |agent: Option<&'static str>, root: Option<&'static str>| {
            move |k: &str| match k {
                "AI_AGENT" => agent.map(str::to_string),
                "CLAUDE_PLUGIN_ROOT" => root.map(str::to_string),
                _ => None,
            }
        };
        for agent in [
            "claude-code_2-1-333_harness",
            "claude-code_2-1-351_agent",
            "claude-code_2-2-0_harness",
            "claude-code_3-0-0",
        ] {
            assert!(claude_rewakes(env(Some(agent), Some("/p"))), "{agent}");
        }
        for agent in [
            "claude-code_2-1-332_harness",
            "claude-code_2-1_harness",
            "claude-code_2-1-351-1_harness",
            "claude-code_x-1-351_harness",
            "grok_2-1-351",
            "",
        ] {
            assert!(!claude_rewakes(env(Some(agent), Some("/p"))), "{agent}");
        }
        assert!(!claude_rewakes(env(None, Some("/p"))));
        assert!(!claude_rewakes(env(
            Some("claude-code_2-1-351_harness"),
            None
        )));
        assert!(!claude_rewakes(env(
            Some("claude-code_2-1-351_harness"),
            Some("")
        )));
    }

    #[test]
    fn grok_without_a_monitor_is_told_to_start_one() {
        let w = block(
            "grok",
            &json!({"tier": "monitor", "available": false}),
            "/b",
            Some("g"),
        );
        assert_eq!(w["when_idle"], false);
        assert_eq!(
            w["follow_command"],
            "'/b' feedback follow --agent grok --harness-session 'g'"
        );
        assert!(w["do"].as_str().unwrap().contains("monitor tool"));
    }

    #[test]
    fn antigravity_with_an_open_wait_starts_nothing() {
        let w = block(
            "antigravity",
            &json!({"tier": "wait", "available": true, "reason": null}),
            "/b",
            Some("a"),
        );
        assert_eq!(w["via"], "wait");
        assert_eq!(w["when_idle"], true);
        assert_eq!(
            w["do"],
            "Start nothing: a comment sent to you wakes this session by finishing your open \
wait_for_feedback call. End your turn when you are done."
        );
        assert!(w.get("follow_command").is_none(), "{w}");
    }

    #[test]
    fn antigravity_without_a_wait_is_told_to_open_one() {
        let w = block(
            "antigravity",
            &json!({"tier": "wait", "available": false, "reason": "r"}),
            "/b",
            Some("a"),
        );
        assert_eq!(w["when_idle"], false);
        assert_eq!(w["reason"], "r");
        assert_eq!(
            w["do"],
            "A comment will not wake this conversation while it is idle. Call wait_for_feedback \
with no timeout_s now; it runs in the background. Keep exactly one open, then end your turn."
        );
        assert!(w.get("follow_command").is_none(), "{w}");
    }

    #[test]
    fn opencode_starts_nothing_whether_or_not_its_plugin_follows_yet() {
        let on = block(
            "opencode",
            &json!({"tier": "plugin", "available": true, "reason": null}),
            "/b",
            Some("ses_1"),
        );
        assert_eq!(
            (&on["when_idle"], &on["via"]),
            (&json!(true), &json!("plugin"))
        );
        assert_eq!(
            on["do"],
            "Start nothing: a comment sent to you wakes this session through the Clax plugin for \
opencode. End your turn when you are done."
        );
        let off = block(
            "opencode",
            &json!({"tier": "plugin", "available": false, "reason": "r"}),
            "/b",
            Some("ses_1"),
        );
        assert_eq!(
            (&off["when_idle"], &off["reason"]),
            (&json!(false), &json!("r"))
        );
        assert!(
            off["do"]
                .as_str()
                .unwrap()
                .starts_with("Start nothing: the Clax plugin for opencode"),
            "{off}"
        );
        for w in [on, off] {
            assert!(w.get("follow_command").is_none(), "{w}");
        }
    }

    #[test]
    fn a_session_nothing_can_wake_is_told_to_tell_the_person() {
        for (harness, push, hs) in [
            (
                "codex",
                json!({"tier": null, "available": false, "reason": "codex is not on the daemon's PATH"}),
                Some("c"),
            ),
            ("claude", json!({"tier": null, "available": false}), None),
            ("other", json!({"available": false}), Some("x")),
            ("claude", Value::Null, None),
        ] {
            let w = block(harness, &push, "/b", hs);
            assert_eq!(w["when_idle"], false, "{harness}");
            assert!(w.get("follow_command").is_none(), "{harness}");
            assert!(w["do"].as_str().unwrap().contains("Tell the person"), "{w}");
        }
    }

    #[test]
    fn a_codex_session_without_codex_queue_gives_the_person_the_fix() {
        let w = block(
            "codex",
            &json!({"tier": null, "available": false, "reason": "codex is not on the daemon's PATH; native push disabled"}),
            "/b",
            Some("c"),
        );
        let d = w["do"].as_str().unwrap();
        assert!(
            d.contains("Tell the person: \"Codex can't be woken here; running `codex queue`"),
            "{d}"
        );
        assert!(d.contains("codex is not on the daemon's PATH"), "{d}");
        assert!(d.contains("CLAX_CODEX_BIN"), "{d}");
    }

    #[test]
    fn a_codex_session_on_another_machine_is_told_so() {
        let w = block(
            "codex",
            &json!({"tier": null, "available": false, "other_machine": true,
                    "reason": "this Codex session runs on another machine than this Clax"}),
            "/b",
            Some("c"),
        );
        let d = w["do"].as_str().unwrap();
        assert!(
            d.contains("Codex can't be woken here; it runs on another machine than Clax"),
            "{d}"
        );
        assert!(!d.contains("PATH"), "{d}");
    }

    #[test]
    fn the_session_line_says_whether_push_is_available() {
        let on = block(
            "pi",
            &json!({"tier": "inject", "available": true}),
            "/b",
            None,
        );
        assert!(session_line(&on).starts_with("Push: available"));
        let off = block("claude", &json!({"available": false}), "/b", Some("h"));
        let l = session_line(&off);
        assert!(l.starts_with("Push: unavailable in this session;"), "{l}");
        assert!(l.contains("feedback follow --once --agent claude"), "{l}");
        let none = block("codex", &json!({"available": false}), "/b", Some("h"));
        assert!(session_line(&none).contains("Tell the person"));
    }
}
