//! End-to-end tests of `clax queue` against a daemon in a temporary
//! `CLAX_HOME` on a free port: reports are filed into a queue the owner
//! administers through the store, as the reporter routes would file them.

use clax_core::audit::AuditCtx;
use clax_core::queue::ReportersSee;
use clax_store::queues::{ExternalScope, NewQueue, NewReport, ReporterToken};
use clax_testkit::{FAKE_PNG, element_anchor};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};

/// The harness environment a test inherits from the agent running it; every
/// `clax` run here starts without it.
const HARNESS_ENV: [&str; 21] = [
    "CLAX_CHANNEL",
    "CLAX_QUEUE",
    "CLAUDECODE",
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_CI",
    "PI_CODING_AGENT",
    "ANTIGRAVITY_AGENT",
    "ANTIGRAVITY_CONVERSATION_ID",
    "GROK_SESSION_ID",
    "GROK_HOOK_EVENT",
    "GROK_PLUGIN_ROOT",
    "GROK_HOME",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "PI_CODING_AGENT_DIR",
    "CLAX_SESSION_ID",
];

fn clax(home: &Path) -> Command {
    let mut c = Command::new(crate::common::clax());
    for var in HARNESS_ENV {
        c.env_remove(var);
    }
    c.env("CLAX_HOME", home)
        .env("HOME", home.parent().unwrap())
        .env("CLAX_CODEX_BIN", "")
        .env("CLAX_NO_OPEN", "1")
        .env("RUST_LOG", "error");
    c
}

/// A daemon in a temp home with one queue; stopped on drop.
struct Daemon {
    dir: tempfile::TempDir,
    queue: String,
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
        let mut d = Daemon {
            dir,
            queue: String::new(),
        };
        d.queue = d
            .store()
            .create_queue(
                &AuditCtx::DAEMON,
                None,
                NewQueue {
                    name: "App reports".into(),
                    origins: vec!["https://app.example.com".into()],
                    reporters_see: ReportersSee::Own,
                },
            )
            .unwrap()
            .id;
        d
    }
    fn home(&self) -> PathBuf {
        self.dir.path().join("ax")
    }
    fn store(&self) -> clax_store::Store {
        clax_store::Store::open(&clax_core::Home::at(self.home())).unwrap()
    }
    fn info(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.home().join("daemon.json")).unwrap()).unwrap()
    }
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.info()["port"])
    }
    fn token(&self) -> String {
        self.info()["token"].as_str().unwrap().to_string()
    }
    fn http(&self) -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
    }

    /// Files a report into the queue as reporter `emp-1` would, with a
    /// context naming release 0.6.1, a clip and two diagnostics lines;
    /// returns its ID.
    fn file(&self, title: &str, body: &str) -> String {
        let token = ReporterToken {
            queue_id: self.queue.clone(),
            service_grant_id: "g1".into(),
            reporter_id: "emp-1".into(),
            origin: "https://app.example.com".into(),
            public_key: String::new(),
            expires_at: "2099-01-01T00:00:00.000Z".into(),
            profile: None,
        };
        let context = clax_core::report::parse_context(
            &json!({
                "v": 1,
                "captured_at": "2026-10-29T12:00:00Z",
                "release": {"version": "0.6.1", "commit": "abc123"},
                "flags": {"new_totals": true},
                "environment": {"url": "https://app.example.com/invoices/4821",
                    "viewport": {"w": 1280, "h": 800, "dpr": 2}},
                "capture": {"mode": "element", "method": "dom"},
            })
            .to_string(),
        )
        .unwrap();
        let diagnostics = clax_core::report::parse_diagnostics(
            concat!(
                r#"{"at":"2026-10-29T11:59:58Z","level":"error","kind":"console","text":"total mismatch"}"#,
                "\n",
                r#"{"at":"2026-10-29T11:59:59Z","level":"warn","kind":"request","text":"GET /api/invoices → 500 in 12 ms"}"#,
                "\n",
            )
            .as_bytes(),
            "2026-10-29T12:00:00Z",
        )
        .unwrap();
        self.store()
            .file_report(
                &AuditCtx::DAEMON,
                &self.queue,
                Some(&token),
                ExternalScope::Instance,
                NewReport {
                    external_id: Some(format!("invoice:{title}")),
                    url: "https://app.example.com/invoices/4821".into(),
                    title: title.into(),
                    anchor: serde_json::from_value(element_anchor()).unwrap(),
                    body: body.into(),
                    author_name: "emp-1".into(),
                    metadata: Value::Null,
                    revision: None,
                    clip: Some(FAKE_PNG.to_vec()),
                    context: Some(context),
                    server: None,
                    diagnostics: Some(diagnostics),
                },
            )
            .unwrap()
            .id
    }

    /// Registers a live Claude Code session; returns its ID.
    fn session(&self, hsid: &str) -> String {
        let v: Value = self
            .http()
            .post(format!("{}/api/sessions", self.base()))
            .bearer_auth(self.token())
            .json(&json!({"harness": "claude", "harness_session_id": hsid, "cwd": "/w"}))
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["session"]["id"].as_str().unwrap().to_string()
    }

    fn run(&self, args: &[&str]) -> Output {
        clax(&self.home()).args(args).output().unwrap()
    }

    /// Runs `clax queue <args>` with `--queue` from `CLAX_QUEUE`, which must
    /// succeed; its stdout.
    fn queue(&self, args: &[&str]) -> String {
        let out = clax(&self.home())
            .env("CLAX_QUEUE", &self.queue)
            .arg("queue")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "clax queue {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// [`Daemon::queue`] with `--json`: its object.
    fn queue_json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.queue(&all);
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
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

fn ids(v: &Value) -> Vec<&str> {
    v["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect()
}

#[test]
fn ls_and_show_json_carry_context() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");

    let v = d.queue_json(&["ls"]);
    assert_eq!(v["queue"], d.queue.as_str());
    assert_eq!(ids(&v), [tid.as_str()]);
    let r = &v["reports"][0];
    assert_eq!(r["state"], "open");
    assert_eq!(r["context_summary"]["release"]["version"], "0.6.1", "{r}");
    assert_eq!(r["context_summary"]["mode"], "element");

    let text = d.queue(&["ls"]);
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
    assert_eq!(header, ["ID", "STATE", "RELEASE", "AGE", "NOTE"], "{text}");
    let row = lines.next().unwrap();
    assert!(row.starts_with(&tid), "{row}");
    assert!(
        row.contains("open") && row.contains("0.6.1") && row.contains("The total is wrong"),
        "{row}"
    );

    let v = d.queue_json(&["show", &tid]);
    assert_eq!(v["report"]["context"]["release"]["commit"], "abc123", "{v}");
    assert_eq!(v["report"]["context"]["flags"]["new_totals"], true);
    assert_eq!(v["diagnostics"]["capture"], 0);
    assert_eq!(v["diagnostics"]["lines"].as_array().unwrap().len(), 2);
    assert_eq!(v["clip"]["capture"], 0);
    assert!(v.get("feedback").is_none(), "{v}");
    let text = d.queue(&["show", &tid]);
    assert!(
        text.contains("release 0.6.1") && text.contains("The total is wrong"),
        "{text}"
    );

    let v = d.queue_json(&["diagnostics", &tid]);
    assert_eq!(v["capture"], 0);
    assert_eq!(v["lines"][0]["text"], "total mismatch", "{v}");
    let text = d.queue(&["diagnostics", &tid]);
    assert!(text.contains("error  console  total mismatch"), "{text}");

    // Without a queue, `ls` lists the queues.
    let out = d.run(&["queue", "ls", "--json"]);
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["queues"][0]["id"], d.queue.as_str(), "{v}");
}

#[test]
fn claim_fix_then_ls_shows_fix_proposed() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let sid = d.session("fixer");

    // By hand, with no session, a claim is refused and says what to pass.
    let out = clax(&d.home())
        .args(["queue", "claim", &tid, "--queue", &d.queue])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("no_session") && err.contains("--session"),
        "{err}"
    );

    let v = d.queue_json(&["claim", &tid, "--session", &sid]);
    assert_eq!(v["report"]["state"], "claimed", "{v}");
    assert_eq!(v["fence"], 1);
    let text = d.queue(&[
        "renew",
        &tid,
        "--agent",
        "claude",
        "--harness-session",
        "fixer",
    ]);
    assert!(text.starts_with(&format!("renewed {tid} until ")), "{text}");
    let v = d.queue_json(&["reply", &tid, "Looking at it", "--session", &sid]);
    assert_eq!(v["comment"]["author_kind"], "agent", "{v}");

    let v = d.queue_json(&[
        "fix",
        &tid,
        "--session",
        &sid,
        "--summary",
        "Totals now include tax",
        "--url",
        "https://github.com/acme/app/pull/7",
        "--commit",
        "def456",
        "--verify-url",
        "https://app.example.com/invoices/4821",
    ]);
    assert_eq!(v["report"]["state"], "fix_proposed", "{v}");
    assert_eq!(v["report"]["fixes"][0]["commit"], "def456");

    assert!(ids(&d.queue_json(&["ls"])).is_empty());
    let v = d.queue_json(&["ls", "--state", "fix_proposed"]);
    assert_eq!(ids(&v), [tid.as_str()]);
    assert_eq!(
        ids(&d.queue_json(&["ls", "--state", "all"])),
        [tid.as_str()]
    );
    let text = d.queue(&["ls", "--state", "fix_proposed"]);
    assert!(
        text.lines().nth(1).unwrap().contains("fix_proposed"),
        "{text}"
    );
}

#[test]
fn clip_writes_the_png() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let out_dir = tempfile::tempdir().unwrap();

    let path = out_dir.path().join("clip.png");
    let text = d.queue(&["clip", &tid, "-o", path.to_str().unwrap()]);
    assert!(text.contains("capture 0"), "{text}");
    assert_eq!(std::fs::read(&path).unwrap(), FAKE_PNG);

    // By default, `<report>.png` in the working directory.
    let out = clax(&d.home())
        .current_dir(out_dir.path())
        .args(["queue", "clip", &tid, "--queue", &d.queue, "--capture", "0"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read(out_dir.path().join(format!("{tid}.png"))).unwrap(),
        FAKE_PNG
    );

    // A capture that has no clip is refused.
    let out = d.run(&["queue", "clip", &tid, "--queue", &d.queue, "--capture", "1"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no_clip"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn resolve_with_reason() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let sid = d.session("fixer");
    d.queue(&["claim", &tid, "--session", &sid]);

    let out = d.run(&[
        "queue",
        "resolve",
        &tid,
        "--queue",
        &d.queue,
        "--session",
        &sid,
        "--reason",
        "nope",
    ]);
    assert!(!out.status.success(), "an unknown reason is a usage error");

    let v = d.queue_json(&[
        "resolve",
        &tid,
        "--session",
        &sid,
        "--reason",
        "cannot_reproduce",
    ]);
    assert_eq!(v["report"]["state"], "resolved", "{v}");
    assert_eq!(v["report"]["resolve_reason"], "cannot_reproduce");
    let v = d.queue_json(&["ls", "--state", "resolved"]);
    assert_eq!(ids(&v), [tid.as_str()]);
}

/// A running `clax queue follow` whose stdout lines arrive on a channel.
struct Follower {
    child: Child,
    lines: Receiver<String>,
    stderr: BufReader<ChildStderr>,
}

impl Follower {
    fn spawn(d: &Daemon, args: &[&str]) -> Follower {
        let mut child = clax(&d.home())
            .args(["queue", "follow"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Follower {
            child,
            lines,
            stderr,
        }
    }

    /// Blocks until the follower says on stderr that it watches the queue
    /// (its first `queue_watch` answered), or panics with what it said
    /// before it exited.
    fn watching(&mut self) {
        let mut said = String::new();
        loop {
            let mut line = String::new();
            let n = self.stderr.read_line(&mut line).unwrap();
            assert!(n > 0, "the follower exited before watching: {said}");
            if line.starts_with("clax queue follow: watching queue ") {
                return;
            }
            said.push_str(&line);
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn follow_prints_each_filed_report_as_a_json_line() {
    let d = Daemon::start();
    let sid = d.session("fixer");
    let mut f = Follower::spawn(
        &d,
        &[&d.queue, "--session", &sid, "--once", "--poll-secs", "1"],
    );
    // A report filed once the follower watches the queue wakes it.
    f.watching();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let line = f.lines.recv().expect("a line from the follower");
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["event"], "filed", "{v}");
    assert_eq!(v["queue"], d.queue.as_str());
    assert_eq!(v["report_id"], tid.as_str());
    assert_eq!(v["title"], "Invoice 4821");
    assert!(v["url"].as_str().unwrap().starts_with("http"), "{v}");
    assert!(v.get("reopened_by").is_none());
    let st = f.child.wait().unwrap();
    assert!(st.success(), "--once exits 0 after the line");
}

#[test]
fn create_by_hand_makes_the_queue_and_writes_its_grant_to_write_env() {
    let d = Daemon::start();
    let env = d.dir.path().join("app.env");
    let out = d.run(&[
        "queue",
        "create",
        "Invoices",
        "--origin",
        "https://invoices.example.com",
        "--write-env",
        env.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        !stdout.contains("cxq_"),
        "the token stays out of stdout: {stdout}"
    );
    let written = std::fs::read_to_string(&env).unwrap();
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 3, "{written}");
    let qid = lines[0].strip_prefix("CLAX_QUEUE=").unwrap();
    assert!(lines[1].starts_with("CLAX_QUEUE_TOKEN=cxq_"), "{written}");
    assert!(lines[2].starts_with("CLAX_QUEUE_KEY="), "{written}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&env).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let v = d.queue_json(&["ls", "--queue", qid]);
    assert_eq!(v["reports"], json!([]), "{v}");
}

#[test]
fn create_as_an_agent_files_a_request_and_takes_the_grant_once_approved() {
    let d = Daemon::start();
    let agent = |args: &[&str]| {
        clax(&d.home())
            .env("CLAX_CHANNEL", "agent")
            .arg("queue")
            .arg("create")
            .args(args)
            .output()
            .unwrap()
    };
    // Filed, not made: the request waits for the owner.
    let out = agent(&[
        "Invoices",
        "--origin",
        "https://invoices.example.com",
        "--note",
        "for the invoices app",
        "--no-wait",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "pending", "{v}");
    let id = v["request_id"].as_str().unwrap().to_string();
    let store = d.store();
    assert_eq!(
        store.queues_of(None).map(|q| q.len()).ok(),
        Some(1),
        "only the daemon's own queue"
    );
    store
        .approve_queue_request(&AuditCtx::DAEMON, &id, None)
        .unwrap();

    let env = d.dir.path().join("agent.env");
    let out = agent(&[
        "Invoices",
        "--request",
        &id,
        "--write-env",
        env.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("approved: queue "), "{stdout}");
    assert!(!stdout.contains("cxq_"), "{stdout}");
    let written = std::fs::read_to_string(&env).unwrap();
    assert!(written.contains("\nCLAX_QUEUE_TOKEN=cxq_"), "{written}");

    // Read again, the grant was taken.
    let out = agent(&["Invoices", "--request", &id]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("handed over before"), "{stdout}");
    assert!(!stdout.contains("cxq_"), "{stdout}");
}

/// A stand-in for `claude`: run as `claude --add-dir DIR … -p PROMPT
/// OUTCOME`, it checks the report's files are in `$CLAX_REPORT_DIR` and no
/// consumer token reached it, says something on stdout, and writes OUTCOME
/// there as `outcome.json`; with OUTCOME `nothing` it writes none, with
/// `block` it runs until stopped, and with `stubborn` it ignores SIGTERM
/// and leaves a child of its own, whose PID it writes beside itself as
/// `grandchild.pid`.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
test -z "$CLAX_CONSUMER_TOKEN" || exit 7
test -f "$CLAX_REPORT_DIR/report.json" || exit 3
test -f "$CLAX_REPORT_DIR/clip.png" || exit 4
test -f "$CLAX_REPORT_DIR/diagnostics.jsonl" || exit 5
test "$2" = "$CLAX_REPORT_DIR" || exit 6
eval "outcome=\${$#}"
if [ "$outcome" = stubborn ]; then
  trap '' TERM
  tail -f /dev/null &
  echo $! > "$(dirname "$0")/grandchild.pid"
  echo "claude: working"
  exec tail -f /dev/null
fi
echo "claude: working"
if [ "$outcome" = block ]; then exec tail -f /dev/null; fi
test "$outcome" = nothing || printf '%s' "$outcome" > "$CLAX_REPORT_DIR/outcome.json"
"#;

/// A stand-in for `claude` that streams: run with `--allow-edits`'s
/// options and `--output-format stream-json --verbose`, it prints a few
/// steps as Claude Code's `stream-json` does, then writes its last
/// argument as the report's `outcome.json`.
const FAKE_CLAUDE_STREAM: &str = r#"#!/bin/sh
case " $* " in
  *" --permission-mode acceptEdits --allowedTools Bash,Read,Edit,Write --output-format stream-json --verbose -p "*) ;;
  *) exit 9 ;;
esac
cat <<JSON
{"type":"system","subtype":"init","cwd":"/w","session_id":"s"}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"$CLAX_REPORT_DIR/report.json"}}]},"session_id":"s"}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"..."}]},"session_id":"s"}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cargo test -p app totals"}}]},"session_id":"s"}
{"type":"assistant","message":{"content":[{"type":"text","text":"The total skipped tax. Fixed on fix-totals."}]},"session_id":"s"}
{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s"}
JSON
eval "outcome=\${$#}"
printf '%s' "$outcome" > "$CLAX_REPORT_DIR/outcome.json"
"#;

/// A stand-in for `codex`: run as `codex exec --add-dir DIR OUTCOME
/// PROMPT`, it writes OUTCOME as the report's `outcome.json`.
const FAKE_CODEX: &str = r#"#!/bin/sh
test "$1 $2 $3" = "exec --add-dir $CLAX_REPORT_DIR" || exit 6
case "$5" in *"$CLAX_REPORT_DIR/outcome.json"*) ;; *) exit 8 ;; esac
printf '%s' "$4" > "$CLAX_REPORT_DIR/outcome.json"
"#;

/// A program for `--exec`: run as `work OUTCOME PROMPT`, it writes OUTCOME
/// as the report's `outcome.json`; with OUTCOME `nothing` it writes none.
const FAKE_WORK: &str = r#"#!/bin/sh
test -z "$CLAX_CONSUMER_TOKEN" || exit 7
case "$2" in *"$CLAX_REPORT_DIR/outcome.json"*) ;; *) exit 8 ;; esac
test "$1" = nothing || printf '%s' "$1" > "$CLAX_REPORT_DIR/outcome.json"
"#;

/// `PATH` with `program`'s directory first.
fn path_with(program: &Path) -> std::ffi::OsString {
    let mut dirs = vec![program.parent().unwrap().to_path_buf()];
    dirs.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    std::env::join_paths(dirs).unwrap()
}

impl Daemon {
    /// The stand-in `claude`, installed once in the test's directory.
    fn fake_claude(&self) -> PathBuf {
        clax_fake_exe::install(&self.dir.path().join("bin").join("claude"), FAKE_CLAUDE)
    }

    /// Runs `clax queue consume --agent claude <args> -- <outcome>` with
    /// the stand-in `claude` as `home`'s CLI.
    fn consume(&self, home: &Path, args: &[&str], outcome: &str) -> Output {
        clax(home)
            .env("PATH", path_with(&self.fake_claude()))
            .args(["queue", "consume", "--agent", "claude"])
            .args(args)
            .args(["--", outcome])
            .output()
            .unwrap()
    }

    /// Report `tid` as the owner reads it.
    fn report(&self, tid: &str) -> Value {
        self.queue_json(&["show", tid])["report"].clone()
    }
}

#[test]
fn consume_works_an_offered_report_with_the_owners_credentials() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let text = d.queue(&["consumer", "add", "ci", "--auto"]);
    assert!(text.starts_with("added consumer ci (auto)"), "{text}");
    assert!(text.contains("CLAX_CONSUMER_TOKEN=cxk_"), "{text}");
    let text = d.queue(&["consumer", "ls"]);
    assert!(text.contains("ci") && text.contains("auto"), "{text}");

    let out = d.consume(
        &d.home(),
        &["--queue", &d.queue, "--once"],
        r#"{"outcome":"fix","summary":"Totals now include tax","url":"https://github.com/acme/app/pull/7"}"#,
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let url = format!(
        "http://localhost:{}/queues/{}/{tid}",
        d.info()["port"],
        d.queue
    );
    assert_eq!(stdout, format!("fix proposed: {url}\n"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines[0],
        "warning: without --allow-edits, claude can read each report but may not be allowed to change files or write its outcome"
    );
    assert_eq!(
        lines[1],
        format!(
            "consuming queue {} as \"ci\" with claude: waiting for reports",
            d.queue
        )
    );
    assert_eq!(lines[2], format!("claimed \"Invoice 4821\": {url}"));
    assert!(lines[3].starts_with("running claude in "), "{stderr}");
    assert!(lines[3].contains("; report files in "), "{stderr}");
    let r = d.report(&tid);
    assert_eq!(r["state"], "fix_proposed", "{r}");
    assert_eq!(r["fixes"][0]["proposer_kind"], "consumer");
    assert_eq!(r["fixes"][0]["proposer_name"], "ci");
    assert_eq!(r["fixes"][0]["url"], "https://github.com/acme/app/pull/7");
}

#[test]
fn consume_with_a_token_needs_no_daemon_and_releases_what_it_cannot_post() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let v = d.queue_json(&["consumer", "add", "laptop"]);
    let token = v["token"].as_str().unwrap().to_string();
    let v = d.queue_json(&["send", &tid, "--to", "laptop"]);
    assert_eq!(v["report"]["consumer"]["name"], "laptop", "{v}");

    // Another home, with no daemon: the token and the URL alone.
    let elsewhere = d.dir.path().join("ci");
    let args = ["--report", &tid, "--token", &token, "--url", &d.base()];
    let out = d.consume(&elsewhere, &args, "not json");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.starts_with("released (outcome.json is not an outcome"),
        "{stdout}"
    );
    assert!(!elsewhere.join("daemon.json").exists(), "no daemon started");
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    let note = r["comments"].as_array().unwrap().last().unwrap().clone();
    assert!(
        note["body"]
            .as_str()
            .unwrap()
            .starts_with("clax queue consume: outcome.json"),
        "{note}"
    );

    // Sent again, it is offered again; a reply is posted, then the claim
    // released. With --json, stdout holds the outcome's line alone.
    d.queue(&["send", &tid, "--to", "laptop"]);
    let mut json_args = vec!["--json"];
    json_args.extend_from_slice(&args);
    let out = d.consume(
        &elsewhere,
        &json_args,
        r#"{"outcome":"reply","body":"Which invoice total?"}"#,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(line["outcome"], "reply", "{line}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("claude: working"));
    let r = d.report(&tid);
    assert_eq!(r["state"], "open");
    assert_eq!(
        r["comments"].as_array().unwrap().last().unwrap()["body"],
        "Which invoice total?"
    );

    // The token reaches nothing but its consumer's calls.
    let out = clax(&elsewhere)
        .args(["queue", "consume", "--agent", "claude", "--report", &tid])
        .args(["--url", &d.base()])
        .env("PATH", path_with(&d.fake_claude()))
        .env(
            "CLAX_CONSUMER_TOKEN",
            format!("cxk_{}.{}.nope", d.queue, d.queue),
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("invalid_token"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let text = d.queue(&["send", &tid, "--nobody"]);
    assert_eq!(text.trim(), format!("sent {tid} to no consumer"));
    let text = d.queue(&["consumer", "mode", "laptop", "auto"]);
    assert_eq!(text.trim(), "consumer laptop is auto");
    let text = d.queue(&["consumer", "rm", "laptop"]);
    assert_eq!(text.trim(), "removed consumer laptop");
}

#[test]
fn consume_shows_claudes_steps_and_lets_it_edit_when_asked() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let claude = clax_fake_exe::install(
        &d.dir.path().join("stream").join("claude"),
        FAKE_CLAUDE_STREAM,
    );
    let out = clax(&d.home())
        .env("PATH", path_with(&claude))
        .args(["queue", "consume", "--queue", &d.queue, "--once"])
        .args(["--agent", "claude", "--allow-edits", "--json", "--"])
        .arg(r#"{"outcome":"fix","summary":"Totals include tax, on branch fix-totals"}"#)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let line: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(line["outcome"], "fix", "{line}");
    assert!(!stderr.contains("warning:"), "{stderr}");
    let steps: Vec<&str> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("  "))
        .collect();
    assert_eq!(
        steps,
        [
            "reading report.json",
            "running: cargo test -p app totals",
            "The total skipped tax. Fixed on fix-totals.",
        ],
        "{stderr}"
    );
    assert_eq!(d.report(&tid)["state"], "fix_proposed");
}

#[test]
fn consume_without_leave_to_edit_warns_and_says_why_nothing_was_written() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let args = ["--queue", d.queue.as_str(), "--report", tid.as_str()];
    let out = d.consume(&d.home(), &args, "nothing");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.starts_with("warning: without --allow-edits, claude "),
        "{stderr}"
    );
    let why = "claude wrote no outcome.json, and ran without --allow-edits, which may have kept it from writing one";
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with(&format!("released ({why}): ")),
        "{stdout}"
    );
    let r = d.report(&tid);
    let note = r["comments"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(note["body"], format!("clax queue consume: {why}"), "{note}");

    // A permission option of the user's own is leave enough.
    d.queue(&["send", &tid, "--to", "ci"]);
    let out = clax(&d.home())
        .env("PATH", path_with(&d.fake_claude()))
        .args(["queue", "consume", "--agent", "claude"])
        .args(args)
        .args(["--", "--permission-mode", "bypassPermissions", "nothing"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("warning:"), "{stderr}");
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .starts_with("released (claude wrote no outcome.json): "),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn consume_prints_its_prompt() {
    let d = Daemon::start();
    let extra = d.dir.path().join("extra.md");
    std::fs::write(&extra, "Use pnpm, not npm.\n").unwrap();
    let out = clax(&d.home())
        .args([
            "queue",
            "consume",
            "--print-prompt",
            "--pr",
            "--instructions",
        ])
        .arg(&extra)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("`<report directory>/outcome.json`"), "{text}");
    assert!(text.contains("open a pull request"), "{text}");
    assert!(text.trim_end().ends_with("Use pnpm, not npm."), "{text}");
}

#[test]
fn consume_without_claude_claims_nothing() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let out = clax(&d.home())
        .env("PATH", d.dir.path().join("nowhere"))
        .args(["queue", "consume", "--queue", &d.queue, "--once"])
        .args(["--agent", "claude"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot find claude"), "{err}");
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert_eq!(r["comments"].as_array().unwrap().len(), 1, "{r}");
    let v = d.queue_json(&["consumer", "ls"]);
    assert_eq!(v["consumers"].as_array().unwrap().len(), 1);
}

#[test]
fn consume_works_a_report_with_the_harness_named() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let codex = clax_fake_exe::install(&d.dir.path().join("bin").join("codex"), FAKE_CODEX);
    let out = clax(&d.home())
        .env("PATH", path_with(&codex))
        .args(["queue", "consume", "--queue", &d.queue, "--once"])
        .args(["--agent", "codex", "--"])
        .arg(r#"{"outcome":"fix","summary":"Totals now include tax"}"#)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("fix proposed: "));
    assert_eq!(d.report(&tid)["state"], "fix_proposed");
}

#[test]
fn consume_works_a_report_with_the_program_named() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    let other = d.file("Invoice 4822", "The date is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let work = clax_fake_exe::install(&d.dir.path().join("bin").join("work"), FAKE_WORK);
    let run = |tid: &str, outcome: &str| {
        clax(&d.home())
            .args(["queue", "consume", "--queue", &d.queue])
            .args(["--report", tid, "--exec"])
            .arg(&work)
            .args(["--", outcome])
            .output()
            .unwrap()
    };
    let out = run(&tid, "nothing");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout)
            .split(':')
            .next()
            .unwrap(),
        "released (work wrote no outcome.json)"
    );
    assert_eq!(d.report(&tid)["state"], "open");

    let out = run(
        &other,
        r#"{"outcome":"fix","summary":"The date is the due date"}"#,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(d.report(&other)["state"], "fix_proposed");

    let out = clax(&d.home())
        .args(["queue", "consume", "--agent", "codex", "--exec"])
        .arg(&work)
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn consume_stops_claude_when_its_claim_is_gone_and_posts_nothing() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let mut child = clax(&d.home())
        .env("PATH", path_with(&d.fake_claude()))
        .args(["queue", "consume", "--queue", &d.queue, "--report", &tid])
        .args(["--agent", "claude", "--renew-secs", "1", "--", "block"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _stop = Stop(child.id());
    let err = BufReader::new(child.stderr.take().unwrap());
    let (said, lines) = channel();
    std::thread::spawn(move || {
        for l in err.lines().map_while(Result::ok) {
            let _ = said.send(l);
        }
    });
    while !clax_testkit::recv_within("claude starts", &lines).contains("claude: working") {}
    let r = d
        .http()
        .post(format!(
            "{}/api/queues/{}/reports/{tid}/release",
            d.base(),
            d.queue
        ))
        .bearer_auth(d.token())
        .json(&json!({}))
        .send()
        .unwrap();
    assert_eq!(r.status(), 200);
    let (exited, ended) = channel();
    std::thread::spawn(move || {
        let _ = exited.send(child.wait_with_output());
    });
    let out = clax_testkit::recv_within("consume exits", &ended).unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("lost the claim: "), "{stdout}");
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["fixes"].as_array().is_none_or(Vec::is_empty), "{r}");
    let last = r["comments"].as_array().unwrap().last().unwrap().clone();
    assert_ne!(last["author_name"], "ci", "{last}");
}

#[test]
fn consume_releases_an_outcome_the_instance_refuses_and_drops_blank_links() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let args = ["--queue", d.queue.as_str(), "--report", tid.as_str()];
    let long = format!(r#"{{"outcome":"fix","summary":"{}"}}"#, "x".repeat(5000));
    let out = d.consume(&d.home(), &args, &long);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("released (the instance refused"),
        "{stdout}"
    );
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["claim"].is_null(), "{r}");

    d.queue(&["send", &tid, "--to", "ci"]);
    let out = d.consume(
        &d.home(),
        &args,
        r#"{"outcome":"fix","summary":"Totals include tax","url":"","verify_url":" "}"#,
    );
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("fix proposed: "));
    let r = d.report(&tid);
    assert_eq!(r["state"], "fix_proposed", "{r}");
    assert!(r["fixes"][0].get("url").is_none(), "{r}");
}

#[test]
fn ctrl_c_stops_claudes_whole_group_and_releases_the_report() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let fake = d.fake_claude();
    let grandchild = fake.parent().unwrap().join("grandchild.pid");
    let mut child = clax(&d.home())
        .env("PATH", path_with(&fake))
        .args(["queue", "consume", "--queue", &d.queue, "--report", &tid])
        .args(["--agent", "claude", "--", "stubborn"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let _stop = Stop(pid);
    let err = BufReader::new(child.stderr.take().unwrap());
    let (said, lines) = channel();
    std::thread::spawn(move || {
        for l in err.lines().map_while(Result::ok) {
            let _ = said.send(l);
        }
    });
    while !clax_testkit::recv_within("claude starts", &lines).contains("claude: working") {}
    let gpid = std::fs::read_to_string(&grandchild)
        .unwrap()
        .trim()
        .to_string();
    let (exited, ended) = channel();
    std::thread::spawn(move || {
        let _ = exited.send(child.wait_with_output());
    });
    for _ in 0..2 {
        assert!(
            Command::new("kill")
                .args(["-INT", &pid.to_string()])
                .status()
                .unwrap()
                .success()
        );
    }
    let out = clax_testkit::recv_within("consume exits", &ended).unwrap();
    assert_eq!(out.status.code(), Some(130));
    assert!(
        !Command::new("kill")
            .args(["-0", &gpid])
            .status()
            .unwrap()
            .success(),
        "claude's own child was stopped too"
    );
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["claim"].is_null(), "{r}");
}

impl Daemon {
    /// Starts `clax queue consume --queue <queue> <args>`, with stdin,
    /// stdout and stderr piped; the lines of its stdout arrive on the
    /// receiver.
    fn consume_piped(&self, args: &[&str]) -> (Child, Receiver<String>) {
        let mut child = clax(&self.home())
            .args(["queue", "consume", "--queue", &self.queue])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (said, lines) = channel();
        std::thread::spawn(move || {
            for l in out.lines().map_while(Result::ok) {
                let _ = said.send(l);
            }
        });
        (child, lines)
    }
}

/// The next line on `lines`, as JSON.
fn json_line(what: &str, lines: &Receiver<String>) -> Value {
    let l = clax_testkit::recv_within(what, lines);
    serde_json::from_str(&l).unwrap_or_else(|e| panic!("{what}: {e}: {l}"))
}

/// `child`'s output once it has exited.
fn exited(child: Child) -> Output {
    let (exited, ended) = channel();
    std::thread::spawn(move || {
        let _ = exited.send(child.wait_with_output());
    });
    clax_testkit::recv_within("consume exits", &ended).unwrap()
}

/// The tag stderr lines about report `tid` start with when several are
/// worked at once.
fn tag(tid: &str) -> String {
    format!("[{}] ", &tid[tid.len() - 6..])
}

#[test]
fn consume_without_a_worker_hands_each_report_off_and_posts_its_outcome() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let (child, lines) = d.consume_piped(&["--once", "--json"]);
    let _stop = Stop(child.id());

    let consuming = json_line("the consuming line", &lines);
    let kid = d.queue_json(&["consumer", "ls"])["consumers"][0]["id"].clone();
    assert_eq!(
        consuming,
        json!({"event": "consuming", "queue": d.queue, "consumer": {"id": kid, "name": "ci"},
            "parallel": 1})
    );
    let claimed = json_line("the claimed line", &lines);
    let url = format!(
        "http://localhost:{}/queues/{}/{tid}",
        d.info()["port"],
        d.queue
    );
    assert_eq!(claimed["event"], "claimed", "{claimed}");
    assert_eq!(claimed["report"], tid.as_str());
    assert_eq!(claimed["url"], url.as_str());
    assert_eq!(claimed["title"], "Invoice 4821");
    let dir = PathBuf::from(claimed["dir"].as_str().unwrap());
    let instructions = dir.join("instructions.md");
    assert_eq!(claimed["instructions"], instructions.to_str().unwrap());
    let text = std::fs::read_to_string(&instructions).unwrap();
    assert!(
        text.contains(&format!("`{}/outcome.json`", dir.display())),
        "{text}"
    );
    assert!(dir.join("report.json").is_file());
    assert_eq!(d.report(&tid)["state"], "claimed");

    std::fs::write(
        dir.join("outcome.json"),
        r#"{"outcome":"fix","summary":"Totals now include tax"}"#,
    )
    .unwrap();
    let done = json_line("the outcome line", &lines);
    assert_eq!(done, json!({"report": tid, "url": url, "outcome": "fix"}));
    let out = exited(child);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        stderr.lines().next(),
        Some(format!("consuming queue {} as \"ci\": waiting for reports", d.queue).as_str())
    );
    assert!(
        stderr.contains(&format!("waiting for outcome.json in {}", dir.display())),
        "{stderr}"
    );
    assert!(!stderr.contains("allow-edits"), "{stderr}");
    assert!(!dir.exists(), "its directory is removed");
    assert_eq!(d.report(&tid)["state"], "fix_proposed");
}

#[test]
fn consume_in_parallel_holds_several_reports_at_once() {
    let d = Daemon::start();
    let fix = d.file("Invoice 4821", "The total is wrong");
    let reply = d.file("Invoice 4822", "The date is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let (mut child, lines) = d.consume_piped(&["--parallel", "2", "--json"]);
    let _stop = Stop(child.id());
    let err = BufReader::new(child.stderr.take().unwrap());
    let (said, stderr) = channel();
    std::thread::spawn(move || {
        let _ = said.send(err.lines().map_while(Result::ok).collect::<Vec<_>>());
    });

    assert_eq!(json_line("the consuming line", &lines)["parallel"], 2);
    // Both are claimed before either has an outcome.
    let claimed: Vec<Value> = (0..2)
        .map(|_| json_line("a claimed line", &lines))
        .collect();
    let mut held: Vec<&str> = claimed
        .iter()
        .map(|c| c["report"].as_str().unwrap())
        .collect();
    held.sort_unstable();
    let mut both = [fix.as_str(), reply.as_str()];
    both.sort_unstable();
    assert_eq!(held, both, "{claimed:?}");
    for c in &claimed {
        let dir = Path::new(c["dir"].as_str().unwrap());
        let outcome = if c["report"] == fix.as_str() {
            r#"{"outcome":"fix","summary":"Totals now include tax"}"#
        } else {
            r#"{"outcome":"reply","body":"Which date?"}"#
        };
        std::fs::write(dir.join("outcome.json"), outcome).unwrap();
    }
    let mut posted: Vec<(String, String)> = (0..2)
        .map(|_| {
            let l = json_line("an outcome line", &lines);
            (
                l["report"].as_str().unwrap().into(),
                l["outcome"].as_str().unwrap().into(),
            )
        })
        .collect();
    posted.sort();
    let mut expected = vec![
        (fix.clone(), "fix".to_string()),
        (reply.clone(), "reply".into()),
    ];
    expected.sort();
    assert_eq!(posted, expected);
    assert_eq!(d.report(&fix)["state"], "fix_proposed");
    let r = d.report(&reply);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["claim"].is_null(), "{r}");

    assert!(
        Command::new("kill")
            .arg(child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    exited(child);
    let stderr = clax_testkit::recv_within("stderr closes", &stderr);
    assert_eq!(
        stderr[0],
        format!(
            "consuming queue {} as \"ci\", 2 at a time: waiting for reports",
            d.queue
        )
    );
    for tid in [&fix, &reply] {
        let waiting: Vec<&String> = stderr
            .iter()
            .filter(|l| l.contains("waiting for outcome.json") && l.contains(tid.as_str()))
            .collect();
        assert_eq!(waiting.len(), 1, "{stderr:?}");
        assert!(waiting[0].starts_with(&tag(tid)), "{stderr:?}");
    }
}

#[test]
fn ctrl_c_releases_every_report_held_in_parallel() {
    let d = Daemon::start();
    let first = d.file("Invoice 4821", "The total is wrong");
    let second = d.file("Invoice 4822", "The date is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let (child, lines) = d.consume_piped(&["--parallel", "2"]);
    let pid = child.id();
    let _stop = Stop(pid);
    for _ in 0..2 {
        let l = clax_testkit::recv_within("a claimed line", &lines);
        assert!(l.starts_with("claimed: http://localhost:"), "{l}");
        assert!(l.contains(" in "), "{l}");
    }
    assert!(
        Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    let out = exited(child);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{stderr}");
    assert_eq!(
        stderr.matches("interrupted: released the claim").count(),
        2,
        "{stderr}"
    );
    for tid in [&first, &second] {
        let r = d.report(tid);
        assert_eq!(r["state"], "open", "{r}");
        assert!(r["claim"].is_null(), "{r}");
    }
}

#[test]
fn consume_without_a_worker_refuses_a_workers_options() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    for (args, said) in [
        (
            &["--allow-edits"][..],
            "--allow-edits is for a harness named with --agent: without --agent or --exec, no worker runs",
        ),
        (
            &["--", "--model", "x"][..],
            "arguments after `--` are for --agent's harness or --exec's program",
        ),
        (&["--parallel", "2"][..], "cannot be used with"),
    ] {
        let (child, _) = d.consume_piped(&[&["--once"][..], args].concat());
        let _stop = Stop(child.id());
        let out = exited(child);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(stderr.contains(said), "{args:?}: {stderr}");
    }
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["claim"].is_null(), "{r}");
}

/// Ends process `0` (SIGTERM) when dropped, should a test fail first.
struct Stop(u32);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.to_string()).status();
    }
}

#[test]
fn consume_tells_the_session_named_of_each_claim() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let sid = d.session("fixer");
    let mut f = Follower::spawn(
        &d,
        &[&d.queue, "--session", &sid, "--once", "--poll-secs", "1"],
    );
    f.watching();
    let (child, lines) = d.consume_piped(&["--once", "--json", "--session", &sid]);
    let _stop = Stop(child.id());
    json_line("the consuming line", &lines);
    let claimed = json_line("the claimed line", &lines);
    assert_eq!(claimed["report"], tid.as_str());

    // The session hears of the claim, though it watched only the queue.
    let told = clax_testkit::recv_within("the follower's line", &f.lines);
    let v: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(v["event"], "claimed", "{v}");
    assert_eq!(v["claimed_by"], "ci", "{v}");
    assert_eq!(v["report_id"], tid.as_str(), "{v}");
    assert_eq!(v["title"], "Invoice 4821", "{v}");

    let dir = PathBuf::from(claimed["dir"].as_str().unwrap());
    std::fs::write(dir.join("outcome.json"), r#"{"outcome":"release"}"#).unwrap();
    json_line("the outcome line", &lines);
    let out = exited(child);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("was not told"), "{stderr}");
}

#[test]
fn consume_says_when_the_session_named_was_not_told() {
    let d = Daemon::start();
    d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let (child, lines) = d.consume_piped(&["--once", "--session", "01J0000000000000000000000Z"]);
    let _stop = Stop(child.id());
    let l = clax_testkit::recv_within("the claimed line", &lines);
    let dir = l.rsplit(" in ").next().unwrap().to_string();
    std::fs::write(
        Path::new(&dir).join("outcome.json"),
        r#"{"outcome":"release"}"#,
    )
    .unwrap();
    let out = exited(child);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stderr.contains(
            "session 01J0000000000000000000000Z was not told of the claim: it is not a live session of a member of the queue"
        ),
        "{stderr}"
    );
}

/// Starts `consume` without a worker with `args`, waits for its claim of
/// the one report filed, stops it with `stop`, and checks it exited 130
/// having released the report.
fn stopped_releases_the_report(args: &[&str], stop: impl FnOnce(&mut Child)) {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    let (mut child, lines) = d.consume_piped(args);
    let _stop = Stop(child.id());
    let l = clax_testkit::recv_within("the claimed line", &lines);
    assert!(l.starts_with("claimed: "), "{l}");
    assert_eq!(d.report(&tid)["state"], "claimed");
    stop(&mut child);
    let out = exited(child);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{stderr}");
    assert!(
        stderr.contains("interrupted: released the claim"),
        "{stderr}"
    );
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    assert!(r["claim"].is_null(), "{r}");
}

#[test]
fn stop_on_eof_releases_what_it_holds_when_stdin_closes() {
    stopped_releases_the_report(&["--stop-on-eof"], |child| {
        drop(child.stdin.take());
    });
}

#[test]
fn sigterm_releases_what_it_holds_as_ctrl_c_does() {
    stopped_releases_the_report(&[], |child| {
        assert!(
            Command::new("kill")
                .args(["-TERM", &child.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
    });
}

#[test]
fn a_report_held_past_the_limit_is_released_saying_why() {
    let d = Daemon::start();
    let tid = d.file("Invoice 4821", "The total is wrong");
    d.queue(&["consumer", "add", "ci", "--auto"]);
    // A zero limit (the hidden seconds form) is reached at the first look.
    let (child, lines) = d.consume_piped(&["--once", "--json", "--limit-secs", "0"]);
    let _stop = Stop(child.id());
    json_line("the consuming line", &lines);
    let claimed = json_line("the claimed line", &lines);
    assert_eq!(claimed["report"], tid.as_str());
    let done = json_line("the outcome line", &lines);
    assert_eq!(done["outcome"], "release", "{done}");
    assert_eq!(done["failed"], "no outcome after 0 seconds", "{done}");
    let out = exited(child);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r = d.report(&tid);
    assert_eq!(r["state"], "open", "{r}");
    let note = r["comments"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        note["body"], "clax queue consume: no outcome after 0 seconds",
        "{note}"
    );

    // A worker past the limit is stopped first. Sending the report again
    // is news, so it is offered again.
    d.queue(&["send", &tid, "--to", "ci"]);
    let out = d.consume(
        &d.home(),
        &["--queue", &d.queue, "--once", "--limit-secs", "0"],
        "block",
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.starts_with("released (no outcome after 0 seconds): "),
        "{stdout}"
    );
    assert!(
        stderr.contains("stopped claude: no outcome after 0 seconds"),
        "{stderr}"
    );
}
