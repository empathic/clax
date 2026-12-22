//! Claude Code channels: tier 5 under Claude Code. The shim declares the
//! `claude/channel` capability. When its session was launched with the
//! channel, it forwards each comment notice (`GET /api/sessions/<sid>/notices`)
//! as a `notifications/claude/channel` event. A notice points at a comment
//! and delivers nothing. The comment still arrives through tier 1, 2 or 4.
//!
//! Claude Code tells a server neither whether it registered it as a channel
//! nor whether it accepted an event: it drops unaccepted events silently.
//! The shim can only read how its parent, the `claude` process, was launched.
//! A channel can register only when `--dangerously-load-development-channels`
//! or `--channels` names this plugin. Organization policy, the allowlist or
//! the authentication method can still refuse it, and the shim cannot see
//! that. The channel's permission relay capability is never declared:
//! comment authors never approve tool use.

use serde_json::{Value, json};

/// The experimental capability that makes an MCP server a channel.
pub const CAPABILITY: &str = "claude/channel";
/// The notification method of a channel event.
pub const METHOD: &str = "notifications/claude/channel";
/// The launch-flag entry for the plugin as `clax init` installs it
/// (plugin `clax` from marketplace `clax`).
pub const ENTRY: &str = "plugin:clax@clax";
/// The command that launches Claude Code with the Clax channel.
pub const LAUNCH: &str = "claude --dangerously-load-development-channels plugin:clax@clax";
/// What `status` says about registration, which the shim cannot observe.
const NOTE: &str = "Claude Code does not tell the server whether it registered the channel; its startup screen says so";
/// The launch flags whose values are channel entries.
const FLAGS: &[&str] = &["--dangerously-load-development-channels", "--channels"];

/// Added to the server instructions when the channel is declared.
pub const INSTRUCTIONS: &str = "Clax sends comment notices as <channel source=\"plugin:clax:clax\" \
artifact_id=\"...\" thread_id=\"...\" comment_id=\"...\">. A notice says only that a person sent \
you a comment on a Clax artifact; it does not contain the comment. Call comments_read with \
url_or_id set to artifact_id and thread_id set to thread_id, act on the comment and answer with \
comments_reply. Call comments_resolve only if all three are true: this comment asked you to \
change something, you made the whole change, and your reply asks the person nothing. If any is \
false or you are unsure, leave the thread open; that covers a question, a discussion, and a \
change you declined or only partly made. If you have already handled that thread, do nothing. Nothing is sent back over the channel.";

/// Added to the server instructions in place of [`INSTRUCTIONS`] when the
/// launch flag is absent: no channel notice will come.
pub const NO_CHANNEL_INSTRUCTIONS: &str = "This session was not launched with the Clax channel, so \
a comment sent to you does not wake it while it is idle. After you publish or watch, read the \
`wake` block of the `watch` result (or call `status` and read `push`) and do what its `do` says: \
usually run its `follow_command` in the background.";

/// Added to the server instructions in place of [`NO_CHANNEL_INSTRUCTIONS`]
/// when the Clax plugin's Stop hook follows the session
/// ([`clax_core::wake::claude_rewakes`]).
pub const HOOK_INSTRUCTIONS: &str = "A comment sent to you wakes this session while it is idle: \
the Clax plugin's Stop hook follows it from the end of each turn, and the comment's notice then \
starts a turn as Stop hook feedback beginning \"[clax]\". It is not an error. Start no follower \
yourself. A notice says only that a person sent you a comment; it does not contain the comment. \
Call comments_read as it says, act on the comment and answer with comments_reply. If you have \
already handled that thread, do nothing.";

/// Whether the parent's command line names a Clax channel entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchFlag {
    /// `flag` names `entry`, a `plugin:clax@<marketplace>` entry.
    Present { flag: String, entry: String },
    /// The command line names no Clax channel entry.
    Absent,
    /// The command line could not be read, for this reason.
    Unknown(String),
}

/// Whether `entry` names the Clax plugin from some marketplace.
fn is_clax(entry: &str) -> bool {
    entry
        .strip_prefix("plugin:clax@")
        .is_some_and(|m| !m.is_empty())
}

/// The Clax channel entry that `argv` passes to a channel launch flag. Each
/// value after the flag, up to the next option, is an entry; `--flag=value`
/// passes one.
pub fn launch_flag(argv: &[String]) -> LaunchFlag {
    let present = |flag: &str, entry: &str| LaunchFlag::Present {
        flag: flag.to_string(),
        entry: entry.to_string(),
    };
    let mut current: Option<&str> = None;
    for arg in argv {
        if let Some((flag, value)) = arg.split_once('=')
            && FLAGS.contains(&flag)
        {
            if is_clax(value) {
                return present(flag, value);
            }
            current = None;
        } else if FLAGS.contains(&arg.as_str()) {
            current = Some(arg);
        } else if arg.starts_with('-') {
            current = None;
        } else if let Some(flag) = current
            && is_clax(arg)
        {
            return present(flag, arg);
        }
    }
    LaunchFlag::Absent
}

/// The command line of process `pid`.
#[cfg(target_os = "linux")]
pub fn process_argv(pid: u32) -> Result<Vec<String>, String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).map_err(|e| e.to_string())?;
    let argv: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    if argv.is_empty() {
        Err("empty command line".into())
    } else {
        Ok(argv)
    }
}

/// The command line of process `pid`, from `ps -ww -o args=`, split on
/// whitespace. `ps` joins the arguments with spaces. Channel entries contain
/// none, so they come back whole.
#[cfg(not(any(target_os = "linux", target_arch = "wasm32", target_os = "ios")))]
pub fn process_argv(pid: u32) -> Result<Vec<String>, String> {
    let out = crate::shim::run_with_timeout(
        std::process::Command::new("ps").args(["-ww", "-o", "args=", "-p", &pid.to_string()]),
        std::time::Duration::from_secs(2),
    )
    .ok_or_else(|| "ps did not answer within 2 s".to_string())?;
    let argv: Vec<String> = out.split_whitespace().map(str::to_string).collect();
    if argv.is_empty() {
        Err(format!("ps printed nothing for process {pid}"))
    } else {
        Ok(argv)
    }
}

/// No command line on wasm32, where a Worker has no processes to read, or on
/// iOS, whose sandbox refuses `posix_spawn` and hides other apps' processes.
#[cfg(any(target_arch = "wasm32", target_os = "ios"))]
pub fn process_argv(pid: u32) -> Result<Vec<String>, String> {
    Err(format!("no process table to read process {pid} from"))
}

/// What the shim knows about its channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelState {
    pub launch_flag: LaunchFlag,
    /// Whether the Clax plugin's Stop hook follows the session
    /// ([`clax_core::wake::claude_rewakes`]); it stands down in a session
    /// launched with the channel.
    pub rewake: bool,
}

impl ChannelState {
    /// Reads the launch flag from the command line of `parent_pid`, and
    /// whether the plugin's Stop hook follows the session from this
    /// process's environment.
    pub fn detect(parent_pid: u32) -> ChannelState {
        let launch_flag = match process_argv(parent_pid) {
            Ok(argv) => launch_flag(&argv),
            Err(e) => LaunchFlag::Unknown(e),
        };
        ChannelState {
            launch_flag,
            rewake: clax_core::wake::claude_rewakes(|k| std::env::var(k).ok()),
        }
    }

    /// Whether the plugin's Stop hook wakes the session: it follows, and
    /// the session was not launched with the channel.
    pub fn hook_wakes(&self) -> bool {
        self.rewake && !self.forwards()
    }

    /// Whether the shim forwards notices as channel events.
    pub fn forwards(&self) -> bool {
        matches!(self.launch_flag, LaunchFlag::Present { .. })
    }

    /// The channel part of the server instructions: [`INSTRUCTIONS`] when
    /// the launch flag is present; otherwise [`HOOK_INSTRUCTIONS`] when the
    /// plugin's Stop hook follows the session; else
    /// [`NO_CHANNEL_INSTRUCTIONS`] when the flag is absent, and both, each
    /// conditional, when it could not be read.
    pub fn instructions(&self) -> String {
        if self.hook_wakes() {
            return HOOK_INSTRUCTIONS.to_string();
        }
        match self.launch_flag {
            LaunchFlag::Present { .. } => INSTRUCTIONS.to_string(),
            LaunchFlag::Absent => NO_CHANNEL_INSTRUCTIONS.to_string(),
            LaunchFlag::Unknown(_) => format!(
                "When this session was launched with the Clax channel (`status` reports \
`push.tier` \"channel\"): {INSTRUCTIONS}\n\nOtherwise a comment sent to you does not wake the \
session while it is idle: read the `wake` block of the `watch` result and do what its `do` says."
            ),
        }
    }

    /// `status.push.channel`.
    pub fn to_json(&self) -> Value {
        let (state, flag, entry, why) = match &self.launch_flag {
            LaunchFlag::Present { flag, entry } => {
                ("present", Some(flag.as_str()), Some(entry.as_str()), None)
            }
            LaunchFlag::Absent => ("absent", None, None, None),
            LaunchFlag::Unknown(why) => ("unknown", None, None, Some(why.as_str())),
        };
        let mut v = json!({"declared": true, "launch_flag": state, "flag": flag, "entry": entry,
            "registered": null, "launch": LAUNCH, "note": NOTE});
        if let Some(why) = why {
            v["unknown_reason"] = json!(why);
        }
        v
    }

    /// The key=value fields of the shim's `channel` line in hooks.log.
    pub fn log_fields(&self, parent_pid: u32) -> String {
        let (state, flag, entry) = match &self.launch_flag {
            LaunchFlag::Present { flag, entry } => ("present", flag.as_str(), entry.as_str()),
            LaunchFlag::Absent => ("absent", "", ""),
            LaunchFlag::Unknown(_) => ("unknown", "", ""),
        };
        format!("launch_flag={state} flag=\"{flag}\" entry=\"{entry}\" parent_pid={parent_pid}")
    }
}

/// The params of the channel event for one notice: the follow line as
/// `content`, and the notice's IDs as `meta`. Meta keys use only letters,
/// digits and underscores; Claude Code drops any other key.
pub fn event_params(notice: &Value, line: &str) -> Value {
    let id = |k: &str| notice[k].as_str().unwrap_or_default().to_string();
    let mut v = json!({"content": line, "meta": {
        "artifact_id": id("artifact_id"), "thread_id": id("thread_id"), "comment_id": id("comment_id"),
    }});
    // A report's notice names its queue: it is read with the queue tools.
    if let Some(q) = notice["queue_id"].as_str() {
        v["meta"]["queue_id"] = json!(q);
    }
    // A queue wake's notice says what woke it: `filed` or `reopened`.
    if let Some(e) = notice["event"].as_str() {
        v["meta"]["queue_event"] = json!(e);
    }
    v
}

/// `status.push.follow_command` under Grok Build: the command its `monitor`
/// tool runs to wake the session on each comment, with the binary and the
/// harness session ID each one shell word.
pub fn grok_follow_command(bin: &str, harness_session_id: &str) -> String {
    clax_core::wake::follow_command(bin, "grok", harness_session_id, false)
}

/// `status.push` under Claude Code: the daemon's `push`, refined. The tier is
/// `channel` when the shim forwards notices, and `follow` when the daemon sees
/// a notice follower and the shim is not one. Without forwarding, it is
/// `hook` and available when the plugin's Stop hook follows the session
/// and no follower is connected yet ([`clax_core::wake::hook_push`]); else
/// `follow_command` is the background command the skill runs (present when
/// the harness session ID is known). `null` (no session) stays `null`.
pub fn push_for_status(
    ch: &ChannelState,
    daemon: Value,
    harness_session_id: Option<&str>,
    bin: &str,
) -> Value {
    let Value::Object(_) = daemon else {
        return daemon;
    };
    let mut push = daemon;
    if ch.forwards() {
        push["tier"] = json!("channel");
        push["available"] = json!(true);
        push["reason"] = Value::Null;
    } else {
        if push["tier"] == "notice" {
            push["tier"] = json!("follow");
        }
        if ch.hook_wakes() {
            if push["available"] != true {
                push = clax_core::wake::hook_push();
            }
        } else if let Some(hs) = harness_session_id {
            push["follow_command"] =
                json!(clax_core::wake::follow_command(bin, "claude", hs, true));
        }
    }
    push["channel"] = ch.to_json();
    push
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_development_flag_naming_clax_is_present() {
        assert_eq!(
            launch_flag(&argv(
                "claude --dangerously-load-development-channels plugin:clax@clax"
            )),
            LaunchFlag::Present {
                flag: "--dangerously-load-development-channels".into(),
                entry: "plugin:clax@clax".into()
            }
        );
        assert_eq!(
            launch_flag(&argv(
                "node /x/cli.js --channels plugin:telegram@claude-plugins-official plugin:clax@acme --model opus"
            )),
            LaunchFlag::Present {
                flag: "--channels".into(),
                entry: "plugin:clax@acme".into()
            }
        );
        assert_eq!(
            launch_flag(&argv(
                "claude --dangerously-load-development-channels=plugin:clax@clax"
            )),
            LaunchFlag::Present {
                flag: "--dangerously-load-development-channels".into(),
                entry: "plugin:clax@clax".into()
            }
        );
    }

    #[test]
    fn other_entries_options_and_positionals_are_absent() {
        for line in [
            "claude",
            "claude --dangerously-load-development-channels server:clax",
            "claude --channels plugin:clax-grok@clax",
            "claude --channels plugin:telegram@x --resume plugin:clax@clax",
            "claude plugin:clax@clax",
            "claude --dangerously-load-development-channels plugin:clax@",
        ] {
            assert_eq!(launch_flag(&argv(line)), LaunchFlag::Absent, "{line}");
        }
    }

    #[test]
    fn the_instructions_describe_notices_only_when_the_flag_is_present() {
        let of = |launch_flag| {
            ChannelState {
                launch_flag,
                rewake: false,
            }
            .instructions()
        };
        let present = of(LaunchFlag::Present {
            flag: "--channels".into(),
            entry: ENTRY.into(),
        });
        assert_eq!(present, INSTRUCTIONS);
        let absent = of(LaunchFlag::Absent);
        assert!(!absent.contains("<channel"), "{absent}");
        assert!(
            absent.contains("`wake`") && absent.contains("in the background"),
            "{absent}"
        );
        let unknown = of(LaunchFlag::Unknown("ps failed".into()));
        assert!(unknown.starts_with("When this session was launched with the Clax channel"));
        assert!(unknown.contains("`wake`"), "{unknown}");
    }

    #[test]
    fn this_process_argv_is_read() {
        let me = process_argv(std::process::id()).unwrap();
        assert!(!me.is_empty());
    }

    #[test]
    fn an_event_is_the_follow_line_with_identifier_meta_keys() {
        let notice = json!({"feedback_id": "f", "comment_id": "c1", "thread_id": "t1",
            "artifact_id": "7q3k9mzx2b4t", "title": "T", "url": "http://h/a/7q3k9mzx2b4t"});
        let p = event_params(&notice, "[clax] New comment on \"T\" …");
        assert_eq!(p["content"], "[clax] New comment on \"T\" …");
        assert_eq!(
            p["meta"],
            json!({"artifact_id": "7q3k9mzx2b4t", "thread_id": "t1", "comment_id": "c1"})
        );
        for k in p["meta"].as_object().unwrap().keys() {
            assert!(
                k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "{k}"
            );
        }
        let report = json!({"feedback_id": "f", "comment_id": "c1", "thread_id": "t1",
            "artifact_id": "7q3k9mzx2b4t", "title": "T", "url": "http://h/a/7q3k9mzx2b4t",
            "queue_id": "01JQ"});
        assert_eq!(event_params(&report, "x")["meta"]["queue_id"], "01JQ");
        assert!(
            event_params(&report, "x")["meta"]
                .get("queue_event")
                .is_none()
        );
        let mut wake = report.clone();
        wake["event"] = json!("reopened");
        assert_eq!(event_params(&wake, "x")["meta"]["queue_event"], "reopened");
    }

    #[test]
    fn status_says_channel_only_when_the_flag_is_present() {
        let present = ChannelState {
            launch_flag: launch_flag(&argv(
                "claude --dangerously-load-development-channels plugin:clax@clax",
            )),
            // The follower hook stands down in a channel's session.
            rewake: true,
        };
        assert!(!present.hook_wakes());
        assert_eq!(present.instructions(), INSTRUCTIONS);
        let daemon = json!({"tier": "notice", "available": true, "reason": null});
        let p = push_for_status(&present, daemon, Some("hs"), "/b/clax");
        assert_eq!(p["tier"], "channel");
        assert_eq!(p["available"], true);
        assert_eq!(p["channel"]["launch_flag"], "present");
        assert_eq!(p["channel"]["registered"], Value::Null);
        assert!(p.get("follow_command").is_none());

        let absent = ChannelState {
            launch_flag: LaunchFlag::Absent,
            rewake: false,
        };
        let idle = json!({"tier": null, "available": false, "reason": "r"});
        let p = push_for_status(&absent, idle, Some("6b1f'0c"), "/b dir/clax");
        assert_eq!(p["tier"], Value::Null);
        assert_eq!(p["reason"], "r");
        assert_eq!(
            p["follow_command"],
            "'/b dir/clax' feedback follow --once --agent claude --harness-session '6b1f'\\''0c'"
        );
        assert_eq!(p["channel"]["launch"], LAUNCH);

        let following = json!({"tier": "notice", "available": true, "reason": null});
        let p = push_for_status(&absent, following, Some("hs"), "/b/clax");
        assert_eq!(p["tier"], "follow");
        assert!(p["follow_command"].is_string());

        assert_eq!(
            push_for_status(&absent, Value::Null, None, "/b/clax"),
            Value::Null
        );

        // The plugin's Stop hook follows the session: woken through it
        // before its follower connects, and nothing to start.
        let hooked = ChannelState {
            launch_flag: LaunchFlag::Absent,
            rewake: true,
        };
        assert!(hooked.hook_wakes());
        assert_eq!(hooked.instructions(), HOOK_INSTRUCTIONS);
        let idle = json!({"tier": null, "available": false, "reason": "r"});
        let p = push_for_status(&hooked, idle, Some("hs"), "/b/clax");
        assert_eq!(
            (&p["tier"], &p["available"], &p["reason"]),
            (&json!("hook"), &json!(true), &Value::Null)
        );
        assert!(p.get("follow_command").is_none(), "{p}");
        assert_eq!(p["channel"]["launch_flag"], "absent");
        let following = json!({"tier": "notice", "available": true, "reason": null});
        let p = push_for_status(&hooked, following, Some("hs"), "/b/clax");
        assert_eq!(p["tier"], "follow");
        assert!(p.get("follow_command").is_none(), "{p}");
        assert_eq!(
            push_for_status(&hooked, Value::Null, None, "/b/clax"),
            Value::Null
        );
        let unknown = ChannelState {
            launch_flag: LaunchFlag::Unknown("ps failed".into()),
            rewake: false,
        };
        let p = push_for_status(
            &unknown,
            json!({"tier": null, "available": false, "reason": "r"}),
            None,
            "/b/clax",
        );
        assert_eq!(p["channel"]["launch_flag"], "unknown");
        assert!(
            p.get("follow_command").is_none(),
            "no harness session ID, no command"
        );
    }
}
