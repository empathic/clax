//! End-to-end tests of `clax hook`: the built binary is run with fixture
//! stdin against a daemon in a temporary `CLAX_HOME`.
#![warn(clippy::disallowed_methods)]

use clax_fake_exe::clax_bin;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        clax_fake_exe::repo()
            .join("crates/clax-hooks/tests/fixtures")
            .join(name),
    )
    .unwrap()
}

/// How long a wait on something that will happen may take before the test
/// calls it a hang: `clax_testkit::HANG`. A hang guard only: it never
/// decides whether a test passes.
const HANG: Duration = Duration::from_secs(120);

/// The harness environment a test inherits from the agent running it; every
/// `clax` run here starts without it.
const HARNESS_ENV: [&str; 11] = [
    "GROK_SESSION_ID",
    "GROK_HOOK_EVENT",
    "GROK_PLUGIN_ROOT",
    "GROK_HOME",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PROJECT_DIR",
    "CLAX_SESSION_ID",
    "ANTIGRAVITY_AGENT",
    "ANTIGRAVITY_CONVERSATION_ID",
];

fn clax(home: &Path) -> Command {
    let mut c = Command::new(clax_bin(None));
    for var in HARNESS_ENV {
        c.env_remove(var);
    }
    c.env("CLAX_HOME", home)
        .env("CLAX_CODEX_BIN", "")
        .env("CLAX_NO_OPEN", "1")
        .env("RUST_LOG", "error");
    c
}

struct Ran {
    stdout: String,
    code: Option<i32>,
}

/// That no run `log` (hooks.log) records gave up on a timeout: its
/// deadline (`timed out after …`) or a request's.
fn never_timed_out(log: &str) {
    assert!(!log.contains("timed out"), "{log}");
}

fn hook(home: &Path, agent: &str, event: &str, stdin: &[u8]) -> Ran {
    hook_env(home, agent, event, stdin, &[])
}

/// Runs the hook with `stdin` read from a file, so the whole input is
/// there when it starts: its deadline never runs while this test waits to
/// be scheduled to write it.
fn hook_env(home: &Path, agent: &str, event: &str, stdin: &[u8], env: &[(&str, &str)]) -> Ran {
    let mut input = tempfile::tempfile().unwrap();
    input.write_all(stdin).unwrap();
    std::io::Seek::rewind(&mut input).unwrap();
    let mut cmd = clax(home);
    cmd.args(["hook", "--agent", agent, event])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.spawn().unwrap().wait_with_output().unwrap();
    Ran {
        stdout: String::from_utf8(out.stdout).unwrap(),
        code: out.status.code(),
    }
}

/// A daemon in a temp home; stopped on drop.
struct Daemon {
    dir: tempfile::TempDir,
    viewer: std::sync::OnceLock<String>,
}

impl Daemon {
    fn start() -> Daemon {
        let dir = tempfile::tempdir().unwrap();
        let st = clax(&dir.path().join("ax"))
            .args(["--port", "0", "serve"])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());
        Daemon {
            dir,
            viewer: std::sync::OnceLock::new(),
        }
    }
    fn home(&self) -> PathBuf {
        self.dir.path().join("ax")
    }
    fn info(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.home().join("daemon.json")).unwrap()).unwrap()
    }
    fn sessions(&self, live: bool) -> Vec<Value> {
        let url = format!(
            "http://127.0.0.1:{}/api/sessions?live={live}",
            self.info()["port"]
        );
        let c = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let token = self.info()["token"].as_str().unwrap().to_string();
        let v: Value = c
            .get(url)
            .bearer_auth(token)
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["sessions"].as_array().unwrap().clone()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = clax(&self.home())
            .arg("stop")
            .stdout(Stdio::null())
            .status();
    }
}

impl Daemon {
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.info()["port"])
    }
    /// A client that speaks as a browser of this machine's: an unnamed
    /// viewer the daemon minted for the tests (its debug-build route), as a
    /// request with no credential at all is refused before any route.
    fn http(&self) -> reqwest::blocking::Client {
        let cookie = self.viewer.get_or_init(|| {
            let v: Value = reqwest::blocking::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .post(format!("{}/api/_test/viewers", self.base()))
                .bearer_auth(self.token())
                .send()
                .unwrap()
                .json()
                .unwrap();
            v["cookie"].as_str().unwrap().to_string()
        });
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::COOKIE,
            format!("clax_viewer={cookie}").parse().unwrap(),
        );
        reqwest::blocking::Client::builder()
            .no_proxy()
            .default_headers(headers)
            .build()
            .unwrap()
    }
    fn token(&self) -> String {
        self.info()["token"].as_str().unwrap().to_string()
    }

    /// Registers the session a shim would, then publishes as it (which
    /// watches the artifact, replies armed).
    fn session_with_artifact(&self, harness: &str, hsid: &str) -> (String, String) {
        self.registered_with_artifact(&serde_json::json!({"harness": harness, "harness_session_id": hsid, "cwd": "/tmp/project"}))
    }

    /// Registers a session with `body`, then publishes as it (which watches
    /// the artifact, replies armed).
    fn registered_with_artifact(&self, body: &Value) -> (String, String) {
        let s: Value = self
            .http()
            .post(format!("{}/api/sessions", self.base()))
            .bearer_auth(self.token())
            .json(body)
            .send()
            .unwrap()
            .json()
            .unwrap();
        let sid = s["session"]["id"].as_str().unwrap().to_string();
        let a: Value = self
            .http()
            .post(format!("{}/api/artifacts", self.base()))
            .bearer_auth(self.token())
            .header("x-clax-session", &sid)
            .json(&serde_json::json!({"contract": "clax@1.0", "title": "Hooked", "files": {"index.html": {"content": "<h2>Goals</h2>", "encoding": "utf8"}}}))
            .send()
            .unwrap()
            .json()
            .unwrap();
        (sid, a["artifact"]["id"].as_str().unwrap().to_string())
    }

    /// The session's undelivered feedback, read without waiting (this
    /// delivers it).
    fn pending(&self, sid: &str) -> Vec<Value> {
        let v: Value = self
            .http()
            .get(format!(
                "{}/api/sessions/{sid}/feedback?tier=wait",
                self.base()
            ))
            .bearer_auth(self.token())
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["feedback"].as_array().unwrap().clone()
    }

    fn session(&self, sid: &str) -> Value {
        let v: Value = self
            .http()
            .get(format!("{}/api/sessions/{sid}", self.base()))
            .bearer_auth(self.token())
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["session"].clone()
    }

    /// A thread sent to the agent (its body mentions @agent).
    fn sent_thread(&self, aid: &str, body: &str) {
        let form = reqwest::blocking::multipart::Form::new()
            .text(
                "anchor",
                r#"{"kind":"element","selector":"body > h2","quote":"Goals"}"#,
            )
            .text("body", format!("@agent {body}"))
            .text("version", "1");
        let res = self
            .http()
            .post(format!("{}/api/artifacts/{aid}/threads", self.base()))
            .multipart(form)
            .send()
            .unwrap();
        assert_eq!(res.status(), 201);
    }
}

fn one_line_json(out: &str) -> Value {
    assert_eq!(out.lines().count(), 1, "{out:?}");
    serde_json::from_str(out).unwrap()
}

fn lifecycle(agent: &str, harness_session_id: &str) {
    let d = Daemon::start();
    let start = fixture(&format!("{agent}-session-start.json"));

    let r = hook(&d.home(), agent, "session-start", &start);
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    let url = format!("http://localhost:{}/", d.info()["port"]);
    assert!(text.contains(&url), "{text} lacks {url}");

    let live = d.sessions(true);
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0]["harness"], agent);
    assert_eq!(live[0]["harness_session_id"], harness_session_id);
    assert_eq!(live[0]["parent_pid"], std::process::id());

    // Idempotent.
    let first_id = live[0]["id"].clone();
    let r = hook(&d.home(), agent, "session-start", &start);
    assert_eq!(r.code, Some(0));
    assert_eq!(d.sessions(true)[0]["id"], first_id);
    assert_eq!(d.sessions(true).len(), 1);

    let stamp = d
        .home()
        .join("run/tool-hook")
        .join(format!("{agent}-{harness_session_id}"));
    std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
    std::fs::write(&stamp, "").unwrap();
    let end = fixture(&format!("{agent}-session-end.json"));
    let r = hook(&d.home(), agent, "session-end", &end);
    assert_eq!(r.code, Some(0));
    assert_eq!(r.stdout, "");
    assert!(!stamp.exists(), "session-end removes the PostToolUse stamp");
    assert!(d.sessions(true).is_empty());
    let all = d.sessions(false);
    assert_eq!(all.len(), 1);
    assert!(all[0]["ended_at"].is_string(), "{all:?}");
}

#[test]
fn claude_session_lifecycle() {
    lifecycle("claude", "cc-hook-1");
}

#[test]
fn codex_session_lifecycle() {
    lifecycle("codex", "cx-hook-1");
}

#[test]
fn unusable_stdin_prints_nothing() {
    let d = Daemon::start();
    for name in ["malformed.json", "empty.json"] {
        for event in ["session-start", "session-end", "stop", "prompt", "tool"] {
            let r = hook(&d.home(), "claude", event, &fixture(name));
            assert_eq!(r.code, Some(0), "{name} {event}");
            assert_eq!(r.stdout, "", "{name} {event}");
        }
    }
    // Every run ended on its own, none on its deadline.
    let log = d.hooks_log();
    assert_eq!(log.lines().count(), 10, "{log}");
    never_timed_out(&log);
    assert!(d.sessions(false).is_empty());
}

#[test]
fn no_daemon_prints_nothing_and_starts_none() {
    const EVENTS: [&str; 5] = ["session-start", "session-end", "stop", "prompt", "tool"];
    for (agent, input) in [
        ("claude", "claude-session-start.json"),
        ("antigravity", "antigravity-stop.json"),
        ("opencode", "opencode-stop.json"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("ax");
        for event in EVENTS {
            let r = hook(&home, agent, event, &fixture(input));
            assert_eq!(
                (r.code, r.stdout.as_str()),
                (Some(0), ""),
                "{agent} {event}"
            );
        }
        // Each run gave up at once on finding no daemon, rather than
        // waiting out its deadline: its log line names that reason, not a
        // timeout. Antigravity's session-start and session-end are not
        // wired and look for no daemon, nor are opencode's hooks but stop
        // and session-end.
        let log = std::fs::read_to_string(home.join("logs/hooks.log")).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 5, "{log}");
        for (line, event) in lines.iter().zip(EVENTS) {
            assert!(line.contains(&format!("event={event} ")), "{line}");
            let unwired = match agent {
                "antigravity" => event.starts_with("session-"),
                "opencode" => !matches!(event, "stop" | "session-end"),
                _ => false,
            };
            let said = if unwired {
                "stderr=\"\""
            } else {
                "stderr=\"no clax daemon is running\""
            };
            assert!(line.ends_with(said), "{line}");
        }
        // Starting a daemon takes the home's start lock before it spawns
        // one, so a run that tried would have left daemon.lock behind it.
        assert!(!home.join("daemon.lock").exists());
        assert!(!home.join("daemon.json").exists());
    }
}

#[test]
fn hook_behind_a_wrapper_shell_joins_the_shim_row() {
    let d = Daemon::start();
    let c = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let info = d.info();
    let res = c
        .post(format!("http://127.0.0.1:{}/api/sessions", info["port"]))
        .bearer_auth(info["token"].as_str().unwrap())
        .json(&serde_json::json!({
            "harness": "codex",
            "cwd": "/tmp/project",
            "pid": 424242,
            "parent_pid": std::process::id(),
        }))
        .send()
        .unwrap();
    assert!(res.status().is_success());
    let shim_id = res.json::<Value>().unwrap()["session"]["id"].clone();

    // `; true` keeps the shell from exec-optimising, so the hook's parent is
    // the shell and the harness (this process) is its parent.
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "'{}' hook --agent codex session-start; true",
            clax_bin(None).display()
        ))
        .env("CLAX_HOME", d.home())
        .env("CLAX_CODEX_BIN", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&fixture("codex-session-start.json"))
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("Clax daemon")
    );

    let all = d.sessions(false);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["id"], shim_id);
    assert_eq!(all[0]["harness_session_id"], "cx-hook-1");
    assert_eq!(all[0]["pid"], 424242);
}

/// A home whose daemon.json names a server that answers `/healthz` and never
/// answers anything else.
fn stalled_daemon() -> tempfile::TempDir {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap_or(0);
                if buf[..n].starts_with(b"GET /healthz") {
                    let body = r#"{"version":"0.0.0","pid":1,"started_at":"x"}"#;
                    let res = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(res.as_bytes());
                } else {
                    // No answer, ever: the socket is held until the client
                    // gives up and closes it.
                    while sock.read(&mut buf).is_ok_and(|n| n > 0) {}
                }
            });
        }
    });
    home_naming(port)
}

/// A home whose daemon.json names a daemon on `port`.
fn home_naming(port: u16) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("ax");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("daemon.json"),
        serde_json::json!({
            "port": port,
            "pid": std::process::id(),
            "token": "t",
            "started_at": "2026-09-28T00:00:00Z",
            "bind": "127.0.0.1",
            "version": "0.0.0",
        })
        .to_string(),
    )
    .unwrap();
    dir
}

/// Shortens each daemon request's timeout (debug builds of `clax hook` read
/// it), so a run against [`stalled_daemon`] gives up on that timeout at once
/// rather than after its budget of seconds.
const SHORT_REQUESTS: [(&str, &str); 1] = [("CLAX_TEST_HOOK_REQUEST_TIMEOUT_MS", "100")];

#[test]
fn session_hooks_give_up_on_their_request_timeout_against_a_stalled_daemon() {
    let dir = stalled_daemon();
    let home = dir.path().join("ax");
    let r = hook_env(
        &home,
        "codex",
        "session-end",
        &fixture("codex-session-end.json"),
        &SHORT_REQUESTS,
    );
    assert_eq!(r.code, Some(0));
    assert_eq!(r.stdout, "");

    // Session start, whose own budget is longer, gives up the same way.
    let r = hook_env(
        &home,
        "codex",
        "session-start",
        &fixture("codex-session-start.json"),
        &SHORT_REQUESTS,
    );
    assert_eq!(r.code, Some(0));

    // Each run gave up on its own bound, which hooks.log names: a request
    // timeout, within the run's deadline. That the end hook's budget fits
    // Codex's 3 s cap and session start's is longer is checked on the
    // budgets themselves (crates/clax-commands/src/commands/hook.rs
    // end_hooks_give_up_inside_their_harnesses_caps), not by timing runs.
    let log = std::fs::read_to_string(home.join("logs/hooks.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    for (line, event) in lines.iter().zip(["session-end", "session-start"]) {
        assert!(line.contains(&format!("event={event} ")), "{log}");
        assert!(
            line.ends_with("timed out\"") || line.contains("stderr=\"timed out after "),
            "{log}"
        );
    }
}

/// Runs `agent`'s Stop hook with `input` once for a session that watches
/// with replies armed and that nothing can wake while idle: it blocks once
/// to say so (no follower, channel or queue in these tests), and the stop
/// that follows is allowed.
fn said_unwoken(d: &Daemon, agent: &str, input: &[u8]) {
    let r = hook(&d.home(), agent, "stop", input);
    let v = one_line_json(&r.stdout);
    assert_eq!(v["decision"], "block", "{v}");
    let reason = v["reason"].as_str().unwrap();
    assert!(reason.starts_with("[clax] You watch 1 "), "{reason}");
    let r = hook(&d.home(), agent, "stop", input);
    assert_eq!(r.stdout, "", "said once");
}

/// [`said_unwoken`] for Claude Code harness session `hsid`.
fn claude_said_unwoken(d: &Daemon, hsid: &str) {
    let mut s: Value = serde_json::from_slice(&fixture("claude-stop.json")).unwrap();
    s["session_id"] = hsid.into();
    said_unwoken(d, "claude", s.to_string().as_bytes());
}

fn stop_loop(agent: &str, hsid: &str) {
    let d = Daemon::start();
    let (_sid, aid) = d.session_with_artifact(agent, hsid);
    let stop = fixture(&format!("{agent}-stop.json"));
    let active = fixture(&format!("{agent}-stop-active.json"));

    // Nothing pending, but nothing wakes the idle session: said once.
    let r = hook(&d.home(), agent, "stop", &stop);
    let v = one_line_json(&r.stdout);
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().unwrap();
    assert!(reason.starts_with("[clax] You watch 1 "), "{reason}");
    if agent == "claude" {
        assert!(
            reason.contains(&format!(
                "feedback follow --once --agent claude --harness-session '{hsid}'"
            )),
            "{reason}"
        );
    }
    let r = hook(&d.home(), agent, "stop", &active);
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "nothing pending, already said: allow the stop"
    );
    let r = hook(&d.home(), agent, "stop", &stop);
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "nothing pending: allow the stop"
    );

    d.sent_thread(&aid, "make it two columns");
    let r = hook(&d.home(), agent, "stop", &stop);
    let v = one_line_json(&r.stdout);
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().unwrap();
    assert!(
        reason
            .starts_with("[clax] 1 comment sent to you:\n[clax] Comment sent to you on \"Hooked\""),
        "{reason}"
    );
    assert!(
        reason.contains("Viewer (not connected): \"@agent make it two columns\""),
        "{reason}"
    );
    never_timed_out(&d.hooks_log());

    let r = hook(&d.home(), agent, "stop", &active);
    assert_eq!(r.stdout, "", "stop_hook_active with nothing new: allow");

    d.sent_thread(&aid, "and the footer");
    let r = hook(&d.home(), agent, "stop", &active);
    assert_eq!(
        one_line_json(&r.stdout)["decision"],
        "block",
        "stop_hook_active with a new row: block once"
    );
    let r = hook(&d.home(), agent, "stop", &active);
    assert_eq!(r.stdout, "", "then allow");
}

#[test]
fn claude_stop_blocks_once_per_new_comment() {
    stop_loop("claude", "cc-hook-1");
}

#[test]
fn codex_stop_blocks_once_per_new_comment() {
    stop_loop("codex", "cx-hook-1");
}

#[test]
fn prompt_hook_adds_pending_feedback_even_without_armed_replies() {
    let d = Daemon::start();
    let (sid, aid) = d.session_with_artifact("claude", "cc-hook-1");
    let res = d
        .http()
        .put(format!("{}/api/sessions/{sid}/watches/{aid}", d.base()))
        .bearer_auth(d.token())
        .json(&serde_json::json!({"replies_armed": false}))
        .send()
        .unwrap();
    assert!(res.status().is_success());
    d.sent_thread(&aid, "tighten the spacing");
    let r = hook(&d.home(), "claude", "stop", &fixture("claude-stop.json"));
    assert_eq!(r.stdout, "", "unarmed: the Stop hook stays out of the way");
    let r = hook(
        &d.home(),
        "claude",
        "prompt",
        &fixture("claude-prompt.json"),
    );
    let v = one_line_json(&r.stdout);
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    assert!(
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("tighten the spacing")
    );
    let r = hook(
        &d.home(),
        "claude",
        "prompt",
        &fixture("claude-prompt.json"),
    );
    // Delivered once: the next prompt's context only says where to ask.
    let v = one_line_json(&r.stdout);
    let context = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.starts_with("[clax] If you ask the person anything now, ask ")
            && !context.contains('\n')
            && !context.contains("tighten the spacing"),
        "{context}"
    );
}

#[test]
fn codex_session_start_records_codex_home() {
    let d = Daemon::start();
    let r = hook_env(
        &d.home(),
        "codex",
        "session-start",
        &fixture("codex-session-start.json"),
        &[("CODEX_HOME", "/tmp/cxh-golden")],
    );
    assert_eq!(r.code, Some(0));
    let id = d.sessions(true)[0]["id"].as_str().unwrap().to_string();
    let v: Value = d
        .http()
        .get(format!("{}/api/sessions/{id}", d.base()))
        .bearer_auth(d.token())
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(v["push"]["codex_home"], "/tmp/cxh-golden");
    assert_eq!(
        v["push"]["reason"], "Codex push is off: CLAX_CODEX_BIN is set empty",
        "the harness disables push"
    );
}

impl Daemon {
    fn working(&self, aid: &str) -> Vec<Value> {
        let v: Value = self
            .http()
            .get(format!("{}/api/artifacts/{aid}/working", self.base()))
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["working"].as_array().unwrap().clone()
    }
    fn skew(&self, secs: i64) {
        let res = self
            .http()
            .post(format!("{}/api/_test/working/skew", self.base()))
            .bearer_auth(self.token())
            .json(&serde_json::json!({"secs": secs}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 200);
    }
}

fn working_through_a_turn(agent: &str, hsid: &str) {
    let d = Daemon::start();
    let (_sid, aid) = d.session_with_artifact(agent, hsid);
    let mut stop_in: Value =
        serde_json::from_slice(&fixture(&format!("{agent}-stop.json"))).unwrap();
    stop_in["session_id"] = hsid.into();
    said_unwoken(&d, agent, stop_in.to_string().as_bytes());
    d.sent_thread(&aid, "tighten the spacing");
    let r = hook(&d.home(), agent, "stop", stop_in.to_string().as_bytes());
    assert_eq!(one_line_json(&r.stdout)["decision"], "block");
    assert_eq!(
        d.working(&aid).len(),
        1,
        "the blocked stop handed the comment over and marked the session"
    );
    d.skew(100);
    let mut tool_in: Value =
        serde_json::from_slice(&fixture(&format!("{agent}-post-tool-use.json"))).unwrap();
    tool_in["session_id"] = hsid.into();
    let r = hook(&d.home(), agent, "tool", tool_in.to_string().as_bytes());
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    d.skew(100);
    assert_eq!(d.working(&aid).len(), 1, "the tool hook renewed at 100 s");
    stop_in["stop_hook_active"] = true.into();
    let r = hook(&d.home(), agent, "stop", stop_in.to_string().as_bytes());
    assert_eq!(r.stdout, "");
    assert!(d.working(&aid).is_empty(), "the turn ended");
}

#[test]
fn claude_working_through_a_turn() {
    working_through_a_turn("claude", "cc-work-1");
}

#[test]
fn codex_working_through_a_turn() {
    working_through_a_turn("codex", "cx-work-1");
}

#[test]
fn a_claude_turn_end_keeps_a_handed_off_thread_while_background_work_runs() {
    let d = Daemon::start();
    let (sid, aid) = d.session_with_artifact("claude", "cc-handoff");
    let mut stop_in: Value = serde_json::from_slice(&fixture("claude-stop.json")).unwrap();
    stop_in["session_id"] = "cc-handoff".into();
    said_unwoken(&d, "claude", stop_in.to_string().as_bytes());
    d.sent_thread(&aid, "two columns");
    let r = hook(&d.home(), "claude", "stop", stop_in.to_string().as_bytes());
    assert_eq!(one_line_json(&r.stdout)["decision"], "block");
    let tid = d.working(&aid)[0]["thread_ids"][0].clone();
    let res = d
        .http()
        .put(format!("{}/api/sessions/{sid}/working/{aid}", d.base()))
        .bearer_auth(d.token())
        .json(&serde_json::json!({"thread_ids": [tid], "background": true}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    stop_in["stop_hook_active"] = true.into();
    stop_in["background_tasks"] = serde_json::json!([
        {"id": "a1", "type": "subagent", "status": "running", "agent_type": "general-purpose"}
    ]);
    let r = hook(&d.home(), "claude", "stop", stop_in.to_string().as_bytes());
    assert_eq!(r.stdout, "");
    assert_eq!(
        d.working(&aid)[0]["background_thread_ids"],
        serde_json::json!([tid]),
        "kept while the subagent runs"
    );
    stop_in["background_tasks"] = serde_json::json!([]);
    let r = hook(&d.home(), "claude", "stop", stop_in.to_string().as_bytes());
    assert_eq!(r.stdout, "");
    assert!(
        d.working(&aid).is_empty(),
        "ended at the turn end with nothing running in the background"
    );
}

#[test]
fn a_batch_blocks_the_stop_once_with_every_thread() {
    let d = Daemon::start();
    let (_sid, aid) = d.session_with_artifact("claude", "cc-batch");
    let mut tids = Vec::new();
    for body in ["one", "two", "three"] {
        let form = reqwest::blocking::multipart::Form::new()
            .text(
                "anchor",
                r#"{"kind":"element","selector":"body > h2","quote":"Goals"}"#,
            )
            .text("body", body)
            .text("version", "1");
        let v: Value = d
            .http()
            .post(format!("{}/api/artifacts/{aid}/threads", d.base()))
            .multipart(form)
            .send()
            .unwrap()
            .json()
            .unwrap();
        tids.push(v["thread"]["id"].as_str().unwrap().to_string());
    }
    let res = d
        .http()
        .post(format!("{}/api/artifacts/{aid}/threads:send", d.base()))
        .json(&serde_json::json!({"thread_ids": tids, "note": "All three"}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let mut stop_in: Value = serde_json::from_slice(&fixture("claude-stop.json")).unwrap();
    stop_in["session_id"] = "cc-batch".into();
    let r = hook(&d.home(), "claude", "stop", stop_in.to_string().as_bytes());
    // The comments come first; that nothing wakes the session is said at
    // the stop after.
    let reason = one_line_json(&r.stdout)["reason"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(reason.starts_with("[clax] 3 comments sent to you:\n[clax] 3 comments on \"Hooked\", sent together by Viewer (not connected). Note: \"All three\"\n"), "{reason}");
    for t in &tids {
        assert!(reason.contains(t.as_str()), "{reason}");
    }
    stop_in["stop_hook_active"] = true.into();
    said_unwoken(&d, "claude", stop_in.to_string().as_bytes());
}

#[test]
fn a_send_to_one_agent_blocks_only_its_stop_and_later_comments_follow_it() {
    let d = Daemon::start();
    let (_owner, aid) = d.session_with_artifact("claude", "cc-owner");
    let w: Value = d.http().post(format!("{}/api/sessions", d.base())).bearer_auth(d.token())
        .json(&serde_json::json!({"harness": "claude", "harness_session_id": "cc-watcher", "cwd": "/tmp/project"}))
        .send().unwrap().json().unwrap();
    let watcher = w["session"]["id"].as_str().unwrap().to_string();
    let res = d
        .http()
        .put(format!("{}/api/sessions/{watcher}/watches/{aid}", d.base()))
        .bearer_auth(d.token())
        .send()
        .unwrap();
    assert!(res.status().is_success());
    let a: Value = d
        .http()
        .get(format!("{}/api/artifacts/{aid}", d.base()))
        .send()
        .unwrap()
        .json()
        .unwrap();
    // The watcher watched last, so it is the most recently active live agent and leads the list (Task 15).
    let first = &a["artifact"]["participants"]["agents"][0];
    assert_eq!(first["live"], true);
    let handle = first["handle"].as_str().unwrap().to_string();
    claude_said_unwoken(&d, "cc-owner");
    claude_said_unwoken(&d, "cc-watcher");
    let form = reqwest::blocking::multipart::Form::new()
        .text(
            "anchor",
            r#"{"kind":"element","selector":"body > h2","quote":"Goals"}"#,
        )
        .text("body", "two columns")
        .text("version", "1");
    let t: Value = d
        .http()
        .post(format!("{}/api/artifacts/{aid}/threads", d.base()))
        .multipart(form)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let tid = t["thread"]["id"].as_str().unwrap().to_string();
    let res = d
        .http()
        .post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/send",
            d.base()
        ))
        .json(&serde_json::json!({"to": handle}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);
    let stop = |hsid: &str| {
        let mut s: Value = serde_json::from_slice(&fixture("claude-stop.json")).unwrap();
        s["session_id"] = hsid.into();
        hook(&d.home(), "claude", "stop", s.to_string().as_bytes()).stdout
    };
    assert_eq!(
        stop("cc-owner"),
        "",
        "the owner is not the agent the thread was sent to"
    );
    assert!(
        one_line_json(&stop("cc-watcher"))["reason"]
            .as_str()
            .unwrap()
            .contains("two columns")
    );
    let res = d
        .http()
        .post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/comments",
            d.base()
        ))
        .json(&serde_json::json!({"body": "and the footer"}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 201);
    assert_eq!(
        stop("cc-owner"),
        "",
        "a later comment follows the thread's target"
    );
    assert!(
        one_line_json(&stop("cc-watcher"))["reason"]
            .as_str()
            .unwrap()
            .contains("and the footer")
    );
}

/// A Grok session as its shim registers it: keyed on `GROK_SESSION_ID`,
/// with no cwd yet and a parent that is not the hook's.
fn grok_session_with_artifact(d: &Daemon) -> (String, String) {
    d.registered_with_artifact(&serde_json::json!({
        "harness": "grok",
        "harness_session_id": "019a-grok-1",
        "cwd": "",
        "pid": std::process::id(),
        "parent_pid": 1,
    }))
}

#[test]
fn grok_session_start_joins_by_session_id_and_prints_nothing() {
    let d = Daemon::start();
    let (sid, aid) = grok_session_with_artifact(&d);
    d.sent_thread(&aid, "make it two columns");
    let r = hook(
        &d.home(),
        "grok",
        "session-start",
        &fixture("grok-session-start.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let live = d.sessions(true);
    assert_eq!(live.len(), 1, "joined, not inserted: {live:?}");
    assert_eq!(live[0]["id"], sid.as_str());
    assert_eq!(d.session(&sid)["cwd"], "/tmp/project");
    assert_eq!(d.pending(&sid).len(), 1, "session start delivers nothing");
}

#[test]
fn grok_stop_blocks_once_at_the_end_of_a_turn() {
    let d = Daemon::start();
    let (_sid, aid) = grok_session_with_artifact(&d);
    said_unwoken(&d, "grok", &fixture("grok-stop.json"));
    d.sent_thread(&aid, "make it two columns");
    let r = hook(&d.home(), "grok", "stop", &fixture("grok-stop.json"));
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().unwrap();
    assert!(reason.contains("make it two columns"), "{reason}");
    let r = hook(&d.home(), "grok", "stop", &fixture("grok-stop-active.json"));
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
}

#[test]
fn grok_stop_at_session_end_does_nothing() {
    let d = Daemon::start();
    let (sid, aid) = grok_session_with_artifact(&d);
    d.sent_thread(&aid, "make it two columns");
    let r = hook(
        &d.home(),
        "grok",
        "stop",
        &fixture("grok-stop-shutdown.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert_eq!(d.pending(&sid).len(), 1, "still undelivered");
}

#[test]
fn grok_session_end_ends_the_row_within_its_budget() {
    let d = Daemon::start();
    let (sid, _aid) = grok_session_with_artifact(&d);
    let end = fixture("grok-session-end.json");
    let r = hook(&d.home(), "grok", "session-end", &end);
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.sessions(true).is_empty());
    assert!(d.session(&sid)["ended_at"].is_string());
    // It ended the row before its deadline gave up on it. That the deadline
    // fits Grok Build's 1.5 s is checked on the budget itself
    // (crates/clax-commands/src/commands/hook.rs
    // end_hooks_give_up_inside_their_harnesses_caps).
    never_timed_out(&d.hooks_log());

    // With no daemon it says so rather than waiting.
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("ax");
    let r = hook(&home, "grok", "session-end", &end);
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let log = std::fs::read_to_string(home.join("logs/hooks.log")).unwrap();
    assert!(log.contains("no clax daemon is running"), "{log}");
    never_timed_out(&log);
}

#[test]
fn grok_working_through_a_turn() {
    let d = Daemon::start();
    let (_sid, aid) = grok_session_with_artifact(&d);
    said_unwoken(&d, "grok", &fixture("grok-stop.json"));
    d.sent_thread(&aid, "make it two columns");
    let r = hook(&d.home(), "grok", "stop", &fixture("grok-stop.json"));
    assert_eq!(one_line_json(&r.stdout)["decision"], "block");
    assert_eq!(
        d.working(&aid).len(),
        1,
        "the blocked stop handed the comment over and marked the session"
    );
    let r = hook(
        &d.home(),
        "grok",
        "stop",
        &fixture("grok-stop-shutdown.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert_eq!(
        d.working(&aid).len(),
        1,
        "a stop at session end does not end the turn's records"
    );
    let r = hook(&d.home(), "grok", "stop", &fixture("grok-stop-active.json"));
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.working(&aid).is_empty(), "the turn ended");
}

/// The conversation ID of every `antigravity-*.json` fixture.
const AGY_CONVERSATION: &str = "c0ffee00-0000-4000-8000-000000000001";

/// An Antigravity session as its shim registers it for [`AGY_CONVERSATION`],
/// watching a page it published with replies armed.
fn agy_session_with_artifact(d: &Daemon) -> (String, String) {
    d.session_with_artifact("antigravity", AGY_CONVERSATION)
}

#[test]
fn antigravity_prompt_injects_pending_feedback_as_a_system_message() {
    let d = Daemon::start();
    let (sid, aid) = agy_session_with_artifact(&d);
    d.sent_thread(&aid, "tighten the spacing");
    let pre = fixture("antigravity-pre-invocation.json");
    let r = hook(&d.home(), "antigravity", "prompt", &pre);
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    let text = v["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"));
    assert!(text.contains("tighten the spacing"), "{text}");
    assert_eq!(
        v,
        serde_json::json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]})
    );
    // Not reported as a prompt the person typed: a turn a background result
    // starts runs this hook too.
    let asked = d.get_authed(&format!("/api/sessions/{sid}/where-to-ask"));
    assert_eq!(asked["signals"]["terminal_at"], Value::Null, "{asked}");
    let r = hook(&d.home(), "antigravity", "prompt", &pre);
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "delivered once, and no where-to-ask line without a typed prompt"
    );
}

#[test]
fn antigravity_stop_continues_the_turn_with_feedback() {
    let d = Daemon::start();
    let (_sid, aid) = agy_session_with_artifact(&d);
    d.sent_thread(&aid, "make it two columns");
    let r = hook(
        &d.home(),
        "antigravity",
        "stop",
        &fixture("antigravity-stop.json"),
    );
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    let reason = v["reason"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(
        reason.starts_with("[clax] 1 comment sent to you:\n")
            && reason.contains("make it two columns"),
        "{reason}"
    );
    assert_eq!(
        v,
        serde_json::json!({"decision": "continue", "reason": reason})
    );
    never_timed_out(&d.hooks_log());
}

/// The opencode session ID of every `opencode-*.json` fixture.
const OPENCODE_SESSION: &str = "ses_0c1a2b3c4d5e6f";

#[test]
fn opencode_stop_hands_over_feedback_once_and_says_nothing_of_waking() {
    let d = Daemon::start();
    let (_sid, aid) = d.session_with_artifact("opencode", OPENCODE_SESSION);
    let stop = fixture("opencode-stop.json");
    let r = hook(&d.home(), "opencode", "stop", &stop);
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "the plugin's follower wakes the session: no nudge to start one"
    );
    d.sent_thread(&aid, "make it two columns");
    let r = hook(&d.home(), "opencode", "stop", &stop);
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    let reason = v["reason"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(
        reason.starts_with("[clax] 1 comment sent to you:\n")
            && reason.contains("make it two columns"),
        "{reason}"
    );
    assert_eq!(
        v,
        serde_json::json!({"decision": "block", "reason": reason})
    );
    let r = hook(
        &d.home(),
        "opencode",
        "stop",
        &fixture("opencode-stop-active.json"),
    );
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "handed over once"
    );
    never_timed_out(&d.hooks_log());
}

#[test]
fn opencode_stop_joins_a_session_that_has_no_live_row() {
    let d = Daemon::start();
    let stop = fixture("opencode-stop.json");
    let r = hook(&d.home(), "opencode", "stop", &stop);
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let live = d.sessions(true);
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0]["harness"], "opencode");
    assert_eq!(live[0]["harness_session_id"], OPENCODE_SESSION);
    assert_eq!(live[0]["cwd"], "/tmp/project");

    let r = hook(&d.home(), "opencode", "stop", &stop);
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let again = d.sessions(true);
    assert_eq!(again.len(), 1, "joined, not inserted: {again:?}");
    assert_eq!(again[0]["id"], live[0]["id"]);
}

#[test]
fn opencode_session_end_ends_the_row() {
    let d = Daemon::start();
    let (sid, _aid) = d.session_with_artifact("opencode", OPENCODE_SESSION);
    let r = hook(
        &d.home(),
        "opencode",
        "session-end",
        &fixture("opencode-session-end.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.sessions(true).is_empty());
    assert!(d.session(&sid)["ended_at"].is_string());
}

/// A home whose daemon.json names a server that answers as a daemon with
/// one live Antigravity session, `S`, for [`AGY_CONVERSATION`] and nothing
/// pending, and the `<method> <path>` of each request it answered.
fn recording_daemon() -> (tempfile::TempDir, Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { continue };
            let mut reader = std::io::BufReader::new(sock.try_clone().unwrap());
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let _ = reader.read_exact(&mut vec![0; length]);
            let mut words = request.split_whitespace();
            let line = format!(
                "{} {}",
                words.next().unwrap_or_default(),
                words.next().unwrap_or_default()
            );
            let body = match line.as_str() {
                "GET /healthz" => {
                    serde_json::json!({"version": "0.0.0", "pid": 1, "started_at": "x"})
                }
                "GET /api/sessions?live=true" => serde_json::json!({"sessions": [
                    {"id": "S", "harness": "antigravity", "harness_session_id": AGY_CONVERSATION},
                ]}),
                _ => serde_json::json!({"feedback": [], "answers": [], "text": null}),
            }
            .to_string();
            kept.lock().unwrap().push(line);
            let _ = sock.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    (home_naming(port), seen)
}

#[test]
fn an_antigravity_subagent_is_marked_while_it_runs_and_an_idle_turn_end_ends_a_hand_off() {
    let d = Daemon::start();
    let (sid, aid) = d.registered_with_artifact(&serde_json::json!({
        "harness": "antigravity", "harness_session_id": AGY_CONVERSATION,
        "cwd": "/tmp/project", "parent_pid": std::process::id(),
    }));
    let mut stop_in: Value = serde_json::from_slice(&fixture("antigravity-stop.json")).unwrap();
    d.sent_thread(&aid, "two columns");
    // The comment, then the one reminder that nothing wakes the conversation.
    for said in ["two columns", "wait_for_feedback"] {
        let r = hook(
            &d.home(),
            "antigravity",
            "stop",
            stop_in.to_string().as_bytes(),
        );
        let v = one_line_json(&r.stdout);
        assert!(v["reason"].as_str().unwrap().contains(said), "{v}");
        stop_in["executionNum"] = 1.into();
    }
    let tid = d.working(&aid)[0]["thread_ids"][0].clone();
    let res = d
        .http()
        .put(format!("{}/api/sessions/{sid}/working/{aid}", d.base()))
        .bearer_auth(d.token())
        .json(&serde_json::json!({"thread_ids": [tid], "background": true}))
        .send()
        .unwrap();
    assert_eq!(res.status(), 200);

    let subagent = "5ub00000-0000-4000-8000-000000000002";
    let marker = d
        .home()
        .join("run/agy-subagents")
        .join(std::process::id().to_string())
        .join(subagent);
    let mut pre: Value =
        serde_json::from_slice(&fixture("antigravity-pre-invocation.json")).unwrap();
    pre["conversationId"] = subagent.into();
    let r = hook(
        &d.home(),
        "antigravity",
        "prompt",
        pre.to_string().as_bytes(),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(marker.exists(), "the subagent's first model call marks it");

    let r = hook(
        &d.home(),
        "antigravity",
        "stop",
        stop_in.to_string().as_bytes(),
    );
    assert_eq!(r.stdout, "");
    assert_eq!(d.working(&aid).len(), 1, "kept while the subagent runs");

    let mut sub_stop = stop_in.clone();
    sub_stop["conversationId"] = subagent.into();
    sub_stop["fullyIdle"] = true.into();
    let r = hook(
        &d.home(),
        "antigravity",
        "stop",
        sub_stop.to_string().as_bytes(),
    );
    assert_eq!(r.stdout, "");
    assert!(!marker.exists(), "its stop takes the mark away");
    assert_eq!(d.working(&aid).len(), 1, "a subagent's stop ends nothing");

    stop_in["fullyIdle"] = true.into();
    let r = hook(
        &d.home(),
        "antigravity",
        "stop",
        stop_in.to_string().as_bytes(),
    );
    assert_eq!(r.stdout, "");
    assert!(d.working(&aid).is_empty(), "ended with nothing running");
}

#[test]
fn antigravity_stop_after_a_continue_takes_no_resends() {
    for (input, take) in [
        (
            "antigravity-stop-continued.json",
            "GET /api/sessions/S/feedback?tier=stop_hook&resends=false",
        ),
        (
            "antigravity-stop.json",
            "GET /api/sessions/S/feedback?tier=stop_hook&resends=true",
        ),
    ] {
        let (dir, seen) = recording_daemon();
        let r = hook(
            &dir.path().join("ax"),
            "antigravity",
            "stop",
            &fixture(input),
        );
        assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""), "{input}");
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|l| l == take), "{input}: {seen:?}");
    }
}

#[test]
fn antigravity_stop_on_another_termination_does_nothing() {
    let d = Daemon::start();
    let (sid, aid) = agy_session_with_artifact(&d);
    d.sent_thread(&aid, "make it two columns");
    let canceled = fixture("antigravity-stop-canceled.json");
    let r = hook(&d.home(), "antigravity", "stop", &canceled);
    assert_eq!(
        (r.code, r.stdout.as_str()),
        (Some(0), ""),
        "no reminder either"
    );
    assert_eq!(d.pending(&sid).len(), 1, "still undelivered");
}

#[test]
fn antigravity_stop_reminds_once_to_open_a_wait() {
    let d = Daemon::start();
    agy_session_with_artifact(&d);
    let stop = fixture("antigravity-stop.json");
    let r = hook(&d.home(), "antigravity", "stop", &stop);
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    assert_eq!(v["decision"], "continue", "{v}");
    let reason = v["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("[clax] You watch 1 artifact or page for comments sent to you. ")
            && reason.contains("Call wait_for_feedback with no timeout_s now"),
        "{reason}"
    );
    let r = hook(&d.home(), "antigravity", "stop", &stop);
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""), "said once");
}

#[test]
fn antigravity_hooks_do_nothing_for_an_unknown_conversation() {
    let d = Daemon::start();
    for (event, input) in [
        ("stop", "antigravity-stop.json"),
        ("prompt", "antigravity-pre-invocation.json"),
        ("tool", "antigravity-post-tool-use.json"),
    ] {
        let r = hook(&d.home(), "antigravity", event, &fixture(input));
        assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""), "{event}");
    }
    let log = d.hooks_log();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(log.lines().all(|l| l.ends_with("stderr=\"\"")), "{log}");
    assert!(d.sessions(false).is_empty());
}

#[test]
fn antigravity_session_start_and_end_do_nothing() {
    let d = Daemon::start();
    let (sid, aid) = agy_session_with_artifact(&d);
    d.sent_thread(&aid, "make it two columns");
    let input = fixture("antigravity-pre-invocation.json");
    for event in ["session-start", "session-end"] {
        let r = hook(&d.home(), "antigravity", event, &input);
        assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""), "{event}");
    }
    let live = d.sessions(true);
    assert_eq!(
        live.len(),
        1,
        "neither joined nor ended a session: {live:?}"
    );
    assert_eq!(live[0]["id"], sid.as_str());
    assert_eq!(d.pending(&sid).len(), 1, "nothing delivered");
}

#[test]
fn a_claude_code_tool_hook_in_a_grok_session_stands_down() {
    let d = Daemon::start();
    let (_sid, aid) = d.session_with_artifact("claude", "cc-in-grok");
    d.sent_thread(&aid, "tighten the spacing");
    let mut stop_in: Value = serde_json::from_slice(&fixture("claude-stop.json")).unwrap();
    stop_in["session_id"] = "cc-in-grok".into();
    let r = hook(&d.home(), "claude", "stop", stop_in.to_string().as_bytes());
    assert_eq!(one_line_json(&r.stdout)["decision"], "block");
    assert_eq!(d.working(&aid).len(), 1);
    d.skew(100);
    let mut tool_in: Value = serde_json::from_slice(&fixture("claude-post-tool-use.json")).unwrap();
    tool_in["session_id"] = "cc-in-grok".into();
    let r = hook_env(
        &d.home(),
        "claude",
        "tool",
        tool_in.to_string().as_bytes(),
        &[("GROK_HOOK_EVENT", "PostToolUse")],
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    d.skew(100);
    assert!(
        d.working(&aid).is_empty(),
        "the stood-down tool hook renewed nothing"
    );
    let log = std::fs::read_to_string(d.home().join("logs/hooks.log")).unwrap();
    assert!(
        log.contains("standdown mode=hook agent=claude host=grok"),
        "{log}"
    );
}

/// The question of `claude-pre-tool-use-ask.json`.
const ASKED: &str = "Which layout should the report use?";

/// `question` events of an owner's stream (the token's) holding the
/// `questions` topic, which keeps a Clax surface of the owner's open.
struct Surface {
    rx: std::sync::mpsc::Receiver<(String, Value)>,
}

impl Surface {
    fn open(d: &Daemon) -> Surface {
        let (tx, rx) = std::sync::mpsc::channel();
        let res = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(None)
            .build()
            .unwrap()
            .get(format!("{}/api/stream", d.base()))
            .bearer_auth(d.token())
            .send()
            .unwrap();
        assert_eq!(res.status(), 200);
        std::thread::spawn(move || {
            use std::io::BufRead;
            let mut event = String::new();
            for line in std::io::BufReader::new(res).lines() {
                let Ok(line) = line else { return };
                if let Some(e) = line.strip_prefix("event: ") {
                    event = e.to_string();
                } else if let Some(data) = line.strip_prefix("data: ")
                    && tx
                        .send((
                            event.clone(),
                            serde_json::from_str(data).unwrap_or(Value::Null),
                        ))
                        .is_err()
                {
                    return;
                }
            }
        });
        let s = Surface { rx };
        let id = s.next("ready")["stream"].as_str().unwrap().to_string();
        // The stream is the token's alone (opened above without a viewer
        // cookie), so its subscription goes without one too.
        let res = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}/api/stream/{id}", d.base()))
            .bearer_auth(d.token())
            .json(&serde_json::json!({"subscribe": ["questions"]}))
            .send()
            .unwrap();
        assert_eq!(res.status(), 200);
        s
    }

    /// The data of the next `name` event.
    ///
    /// # Panics
    /// Past the [`HANG`] guard.
    #[expect(
        clippy::disallowed_methods,
        reason = "next is the HANG guard on a wait for an event: clax-testkit's recv_within, which these tests do not depend on"
    )]
    fn next(&self, name: &str) -> Value {
        loop {
            let (e, data) = self
                .rx
                .recv_timeout(HANG)
                .unwrap_or_else(|_| panic!("no {name} event after {HANG:?} (hang guard)"));
            if e == name {
                return data;
            }
        }
    }
}

impl Daemon {
    /// Registers the session a Claude Code shim would for `hsid`.
    fn claude_session(&self, hsid: &str) {
        let res = self
            .http()
            .post(format!("{}/api/sessions", self.base()))
            .bearer_auth(self.token())
            .json(&serde_json::json!({"harness": "claude", "harness_session_id": hsid, "cwd": "/tmp/project"}))
            .send()
            .unwrap();
        assert!(res.status().is_success());
    }
    fn post_authed(&self, path: &str, body: Value) -> Value {
        let res = self
            .http()
            .post(format!("{}{path}", self.base()))
            .bearer_auth(self.token())
            .json(&body)
            .send()
            .unwrap();
        assert!(res.status().is_success(), "{path}: {}", res.status());
        res.json().unwrap()
    }
    /// `POST path` with `body` from a browser of the owner's, as a person
    /// answering in Clax: an owner browser session opened as `clax open`
    /// opens one (a login code made with the token, redeemed at `GET
    /// /login`, whose page carries the session's proof). While an agent session is live the token alone would get
    /// 202 `confirmation_pending` for a decision such as a push.
    fn post_as_owner_browser(&self, path: &str, body: Value) -> Value {
        let plain = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let made: Value = plain
            .post(format!("{}/api/browser-login", self.base()))
            .bearer_auth(self.token())
            .send()
            .unwrap()
            .json()
            .unwrap();
        let login = made["path"].as_str().expect("a login path");
        let res = plain.get(format!("{}{login}", self.base())).send().unwrap();
        assert_eq!(res.status(), 200, "the login code is redeemed");
        let name = format!("clax_owner_{}=", self.info()["port"]);
        let cookie = res
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| v.split(';').next())
            .find(|kv| kv.starts_with(&name))
            .expect("an owner cookie")
            .to_string();
        let page = res.text().unwrap();
        let proof = page
            .split_once("data-proof=\"")
            .and_then(|(_, rest)| rest.split('"').next())
            .expect("a login page with a proof")
            .to_string();
        let res = plain
            .post(format!("{}{path}", self.base()))
            .header(reqwest::header::COOKIE, cookie)
            .header("x-clax-owner-proof", proof)
            .json(&body)
            .send()
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
        res.json().unwrap()
    }
    fn get_authed(&self, path: &str) -> Value {
        self.http()
            .get(format!("{}{path}", self.base()))
            .bearer_auth(self.token())
            .send()
            .unwrap()
            .json()
            .unwrap()
    }
    /// Returns once a poll holds question `qid`.
    fn polled(&self, qid: &str) {
        let v = self.get_authed(&format!("/api/_test/questions/{qid}/waiters?until=1"));
        assert_eq!(v["count"], 1, "the hook polls {qid}");
    }
    fn hooks_log(&self) -> String {
        std::fs::read_to_string(self.home().join("logs/hooks.log")).unwrap()
    }
}

/// Runs `clax hook --agent claude ask` with the fixture's input in the
/// background.
fn ask_in_background(d: &Daemon) -> std::thread::JoinHandle<Ran> {
    let home = d.home();
    std::thread::spawn(move || {
        hook(
            &home,
            "claude",
            "ask",
            &fixture("claude-pre-tool-use-ask.json"),
        )
    })
}

#[test]
fn ask_before_the_session_has_a_page_goes_to_the_terminal_at_once() {
    let d = Daemon::start();
    d.claude_session("cc-ask-1");
    let _s = Surface::open(&d);
    let r = hook(
        &d.home(),
        "claude",
        "ask",
        &fixture("claude-pre-tool-use-ask.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(
        d.hooks_log()
            .contains(" ask mode=terminal outcome=terminal waited_s=0")
    );
    let listed = d.get_authed("/api/questions?status=all");
    assert_eq!(listed["questions"][0]["status"], "released");
}

/// Starts `ask` with a surface open for a session that has published a
/// page, and returns the surface, the running hook and the question's ID
/// once the hook polls it.
fn asking(d: &Daemon) -> (Surface, std::thread::JoinHandle<Ran>, String) {
    d.session_with_artifact("claude", "cc-ask-1");
    let s = Surface::open(d);
    let run = ask_in_background(d);
    let q = s.next("question");
    let qid = q["question"]["id"].as_str().unwrap().to_string();
    assert_eq!(q["question"]["source"], "hook");
    d.polled(&qid);
    (s, run, qid)
}

#[test]
fn ask_answered_in_clax_answers_the_tool_call() {
    let d = Daemon::start();
    let (_s, run, qid) = asking(&d);
    // The person answers in their browser: with the agent's session live,
    // the token alone would wait for a browser confirmation.
    d.post_as_owner_browser(
        &format!("/api/questions/{qid}/answer"),
        serde_json::json!({"answers": [{"selected": ["Cards"]}]}),
    );
    let r = run.join().unwrap();
    assert_eq!(r.code, Some(0));
    let v = one_line_json(&r.stdout);
    let out = &v["hookSpecificOutput"];
    assert_eq!(out["hookEventName"], "PreToolUse");
    assert_eq!(out["permissionDecision"], "allow");
    let input: Value = serde_json::from_slice(&fixture("claude-pre-tool-use-ask.json")).unwrap();
    assert_eq!(
        out["updatedInput"]["questions"],
        input["tool_input"]["questions"]
    );
    assert_eq!(out["updatedInput"]["answers"][ASKED], "Cards");
    assert_eq!(
        out["updatedInput"]["annotations"][ASKED]["preview"],
        "[ ] [ ] [ ]"
    );
    let log = d.hooks_log();
    assert!(
        log.contains(" hook agent=claude event=ask ")
            && log.contains(" ask mode=wait outcome=answered waited_s="),
        "{log}"
    );
    assert!(
        !log.contains("layout") && !log.contains("Cards"),
        "no question or answer text: {log}"
    );
}

#[test]
fn ask_skipped_in_clax_denies_the_tool_call() {
    let d = Daemon::start();
    let (_s, run, qid) = asking(&d);
    d.post_authed(
        &format!("/api/questions/{qid}/decline"),
        serde_json::json!({}),
    );
    let r = run.join().unwrap();
    let out = &one_line_json(&r.stdout)["hookSpecificOutput"];
    assert_eq!(out["permissionDecision"], "deny");
    assert_eq!(out["permissionDecisionReason"], clax_hooks::ask::DECLINED);
    assert!(d.hooks_log().contains(" ask mode=wait outcome=declined "));
}

#[test]
fn ask_moved_to_the_terminal_or_timed_out_prints_nothing_and_asked_records_the_answer() {
    let d = Daemon::start();
    // Answer in the terminal, pressed in Clax.
    let (_s, run, qid) = asking(&d);
    d.post_authed(
        &format!("/api/questions/{qid}/release"),
        serde_json::json!({}),
    );
    let r = run.join().unwrap();
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.hooks_log().contains(" ask mode=wait outcome=released "));
    // The terminal's answer reaches Clax through `asked`.
    let r = hook(
        &d.home(),
        "claude",
        "asked",
        &fixture("claude-post-tool-use-ask.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let q = d.get_authed(&format!("/api/questions/{qid}"));
    assert_eq!(q["question"]["status"], "answered");
    assert_eq!(q["question"]["answered_via"], "terminal");
    let log = d.hooks_log();
    assert!(log.contains(" event=asked "), "{log}");
    assert!(
        !log.contains("Table") && !log.contains("layout"),
        "no question or answer text: {log}"
    );
    assert_eq!(
        q["question"]["answers"][0]["selected"],
        serde_json::json!(["Table"])
    );

    // The wait runs out (ended at once by the debug expire route): the hook
    // releases the question itself.
    let d = Daemon::start();
    let (_s, run, qid) = asking(&d);
    let v = d.post_authed(
        &format!("/api/_test/questions/{qid}/expire"),
        serde_json::json!({}),
    );
    assert_eq!(v["expired"], 1);
    let r = run.join().unwrap();
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert_eq!(
        d.get_authed(&format!("/api/questions/{qid}"))["question"]["status"],
        "released"
    );
    assert!(d.hooks_log().contains(" ask mode=wait outcome=timeout "));
}

#[test]
fn ask_without_a_surface_goes_to_the_terminal_at_once() {
    let d = Daemon::start();
    d.claude_session("cc-ask-1");
    let r = hook(
        &d.home(),
        "claude",
        "ask",
        &fixture("claude-pre-tool-use-ask.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    never_timed_out(&d.hooks_log());
    assert!(
        d.hooks_log()
            .contains(" ask mode=terminal outcome=terminal waited_s=0")
    );
    let listed = d.get_authed("/api/questions?status=all");
    assert_eq!(listed["questions"][0]["status"], "released");
}

#[test]
fn ask_fails_open_and_other_harnesses_do_nothing() {
    // No daemon: nothing printed, exit 0, an error logged.
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("ax");
    let r = hook(
        &home,
        "claude",
        "ask",
        &fixture("claude-pre-tool-use-ask.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    let log = std::fs::read_to_string(home.join("logs/hooks.log")).unwrap();
    assert!(log.contains("outcome=error"), "{log}");
    // An unknown session, another tool, and other harnesses.
    let d = Daemon::start();
    let r = hook(
        &d.home(),
        "claude",
        "ask",
        &fixture("claude-pre-tool-use-ask.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.hooks_log().contains(" ask mode=- outcome=error "));
    let r = hook(
        &d.home(),
        "claude",
        "ask",
        &fixture("claude-post-tool-use.json"),
    );
    assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
    assert!(d.hooks_log().contains(" ask mode=- outcome=skipped "));
    for agent in ["codex", "grok"] {
        for event in ["ask", "asked"] {
            let r = hook(
                &d.home(),
                agent,
                event,
                &fixture("claude-pre-tool-use-ask.json"),
            );
            assert_eq!(
                (r.code, r.stdout.as_str()),
                (Some(0), ""),
                "{agent} {event}"
            );
        }
    }
    assert_eq!(
        d.get_authed("/api/questions?status=all")["questions"],
        serde_json::json!([])
    );
}
