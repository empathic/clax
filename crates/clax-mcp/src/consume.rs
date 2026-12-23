//! `queue_consume`: how a harness session consumes a queue with `clax queue
//! consume`, which talks to the Clax the queue is on (this one, or with
//! `--remote` another) and prints one JSON line per event.
//!
//! Under Claude Code and Grok Build the session runs the command itself, in
//! its own shell, and each line wakes it through its monitor
//! ([`shell_wake`]). Under every other harness the stdio shim runs it: one
//! process per (Clax session, queue), started as this same `clax` binary on
//! the shim's home and port, with `--json`, `--stop-on-eof` and `--limit`,
//! and a pipe on its standard input that only the shim holds. Its stdout
//! lines (`consuming`, `claimed`, and each report's outcome line) are kept
//! as [`Seen`], which the tool's status is made from; the last lines of its
//! stderr say why it ended. Each claim reaches the session as [`Tell`] says.
//!
//! The process cannot outlive the shim holding claims: closing its standard
//! input stops it as Ctrl-C does (every claim released), and the pipe closes
//! however the shim ends. `stop`, and [`Consumers::stop_all`] when the shim
//! exits, close it and wait for the process, killing it by its handle if it
//! does not end in time.

use crate::render;
use clax_core::wake::{MONITOR_TIMEOUT_MS, shell_quote};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{oneshot, watch};

/// Minutes a report is held with no outcome before the process releases it.
pub const LIMIT_MINUTES: u64 = 60;
/// How long a start waits for the `consuming` line or the process's exit.
const START_WAIT: Duration = Duration::from_secs(15);
/// How long a release waits for the process to post it.
const RELEASE_WAIT: Duration = Duration::from_secs(3);
/// How long a stop waits for the process to release what it holds and exit.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// How long a killed process has to be reaped.
const KILL_WAIT: Duration = Duration::from_secs(2);
/// How long an exit waits for the process's output to be read to its end.
const DRAIN_WAIT: Duration = Duration::from_secs(2);
/// The outcome lines kept: `ended` in a status.
const ENDED_KEPT: usize = 20;
/// The stderr lines kept, the last ones.
const STDERR_KEPT: usize = 20;
/// Deadline for one `codex queue` run.
const CODEX_QUEUE_TIMEOUT: Duration = Duration::from_secs(10);
/// The environment `clax queue consume` is started without: a session
/// consumes with the person's stored credentials, never a consumer token or
/// an instance named in its environment.
const UNSET: [&str; 3] = ["CLAX_CONSUMER_TOKEN", "CLAX_URL", "CLAX_QUEUE"];

/// The notice a session is given of a claim: `line` is the process's
/// `claimed` line, `consumer` the name it runs as. The report's title is the
/// only text in it an app's user wrote, quoted as every notice quotes one.
pub fn claim_notice(queue: &str, consumer: &str, line: &Value) -> String {
    let s = |k: &str| line[k].as_str().unwrap_or_default().to_string();
    format!(
        "[clax] Consumer \"{consumer}\" claimed report {report} in queue {queue}: \"{title}\" ({url}). Its files are in {dir}: give a worker {instructions}, which says how to work it and to end by writing outcome.json there. Call queue_consume with queue \"{queue}\" for every report held.",
        report = s("report"),
        title = clax_core::feedback::notice_title(&s("title")),
        url = s("url"),
        dir = s("dir"),
        instructions = s("instructions"),
    )
}

/// `clax queue consume` of queue `queue` as the session's own shell runs it
/// (`bin` the clax binary), each value one shell word: no consumer token,
/// URL or queue from that shell's environment, as an agent channel.
pub fn consume_command(
    bin: &str,
    queue: &str,
    remote: Option<&str>,
    consumer: Option<&str>,
    parallel: u16,
) -> String {
    let mut c = String::from("env");
    for v in UNSET {
        c.push_str(&format!(" -u {v}"));
    }
    c.push_str(&format!(
        " CLAX_CHANNEL=agent {} --json queue consume {}",
        shell_quote(bin),
        shell_quote(queue)
    ));
    if let Some(r) = remote {
        c.push_str(&format!(" --remote {}", shell_quote(r)));
    }
    if let Some(k) = consumer {
        c.push_str(&format!(" {}", shell_quote(&format!("--as={k}"))));
    }
    c.push_str(&format!(" --parallel {parallel} --limit {LIMIT_MINUTES}"));
    c
}

/// Where Claude Code's run of the command for Clax session `session` and
/// queue `queue` writes its lines, which its monitor follows.
pub fn events_file(session: &str, queue: &str) -> PathBuf {
    std::env::temp_dir().join(format!("clax-consume-{session}-{queue}.jsonl"))
}

/// Makes `path` a regular file only its owner reads and writes (0600),
/// empty when `empty`. A `path` that exists must be such a file already,
/// owned by the owner of `home`: a symbolic link, another user's file or a
/// file others can read is refused, since the system temporary directory
/// may be shared.
pub fn private_file(path: &Path, empty: bool, home: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let mut new = std::fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        new.mode(0o600);
    }
    match new.open(path) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    let ours = {
        use std::os::unix::fs::MetadataExt as _;
        m.is_file() && m.mode() & 0o077 == 0 && m.uid() == std::fs::metadata(home)?.uid()
    };
    #[cfg(not(unix))]
    let ours = {
        let _ = home;
        m.is_file()
    };
    if !ours {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "it exists and is not this user's private file",
        ));
    }
    if empty {
        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)?;
    }
    Ok(())
}

/// What a `queue_consume` start asks of the session.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub remote: Option<String>,
    pub consumer: Option<String>,
    pub parallel: Option<u16>,
}

/// `queue_consume`'s `wake` under a harness whose session runs the command
/// itself and is woken by each line it prints: Grok Build runs
/// `consume_command` as a background shell command that notifies it of each
/// line of JSON (stderr's progress lines are not events); Claude Code's
/// Monitor is killed within [`MONITOR_TIMEOUT_MS`], which
/// would stop the command and release what it holds, so the command runs in
/// a background Bash task writing to [`events_file`], and the Monitor runs
/// `follow_command`, which prints that file's lines (from its first again
/// when restarted). `session` is the Clax session's ID.
pub fn shell_wake(harness: &str, bin: &str, session: &str, queue: &str, s: &Start) -> Value {
    let cmd = consume_command(
        bin,
        queue,
        s.remote.as_deref(),
        s.consumer.as_deref(),
        s.parallel.unwrap_or(1),
    );
    const EVENTS: &str = "each line it prints is an event (`consuming`, a report `claimed` with its `dir` and `instructions`, or a report's outcome)";
    if harness == "grok" {
        return json!({
            "via": "monitor",
            "consume_command": cmd,
            "do": format!("Start consume_command now as a background shell command, exactly as given, with output notifications for the lines that start with {{ (notify_on_output with pattern ^\\{{; on a Grok with a monitor tool, that tool with persistent: true), and keep exactly one running: {EVENTS}, and stopping that command releases every report held."),
        });
    }
    let events = shell_quote(&events_file(session, queue).to_string_lossy());
    json!({
        "via": "monitor",
        "consume_command": format!("{cmd} > {events}"),
        "follow_command": format!("tail -n +1 -F {events}"),
        "do": format!("Start consume_command now with the Bash tool and run_in_background: true, then follow_command with the Monitor tool (timeout_ms {MONITOR_TIMEOUT_MS}; start it again when it expires), exactly as given, and keep exactly one of each running: {EVENTS}, and stopping the consume_command task releases every report held."),
    })
}

/// How each claim reaches the session whose process it is.
#[derive(Clone, Debug)]
pub enum Tell {
    /// `codex queue` gives its notice to Codex thread `thread` (`bin` the
    /// `codex` found, `home` its `CODEX_HOME` when Clax knows it).
    Codex {
        bin: PathBuf,
        thread: String,
        home: Option<String>,
    },
    /// The session's open `queue_consume` with `wait: true` returns
    /// (Antigravity).
    Wait,
    /// Its notice is a line of this file, which the Clax plugin for
    /// opencode follows and gives the session ([`plugin_file`]).
    Plugin(PathBuf),
    /// Nothing wakes the session: why.
    Nothing(String),
}

/// The file whose lines the Clax plugin for opencode gives opencode session
/// `harness_session` as the claims of queue `queue`. The plugin reads its
/// path from the result's `wake.file` (`plugins/opencode/server.ts`).
pub fn plugin_file(harness_session: &str, queue: &str) -> PathBuf {
    std::env::temp_dir().join(format!("clax-consume-{harness_session}-{queue}.txt"))
}

/// The `codex` that `codex queue` runs: `clax_codex_bin` (`CLAX_CODEX_BIN`)
/// when set (empty: none, an executable file: it), else `codex` on `path`.
/// Why there is none otherwise.
pub fn find_codex(
    clax_codex_bin: Option<OsString>,
    path: Option<&OsStr>,
) -> Result<PathBuf, String> {
    match clax_codex_bin {
        Some(v) if v.is_empty() => Err("CLAX_CODEX_BIN is set empty".into()),
        Some(v) if executable(Path::new(&v)) => Ok(PathBuf::from(v)),
        Some(v) => Err(format!(
            "CLAX_CODEX_BIN names {}, which is not an executable file",
            Path::new(&v).display()
        )),
        None => std::env::split_paths(path.unwrap_or_default())
            .map(|d| d.join("codex"))
            .find(|p| executable(p))
            .ok_or_else(|| "codex is not on the Clax tool server's PATH".into()),
    }
}

fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Runs `<bin> queue --thread <thread> --message <message>`, as the daemon
/// does for comments (`clax_realtime::push::run_queue`): `CODEX_HOME` set
/// when known, stdio detached, killed after [`CODEX_QUEUE_TIMEOUT`]. Why it
/// failed, when it did.
async fn codex_queue(
    bin: &Path,
    thread: &str,
    message: &str,
    home: Option<&str>,
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["queue", "--thread", thread, "--message", message])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(h) = home {
        cmd.env("CODEX_HOME", h);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("codex queue could not run: {e}"))?;
    match tokio::time::timeout(CODEX_QUEUE_TIMEOUT, child.wait()).await {
        Ok(Ok(s)) if s.success() => Ok(()),
        Ok(Ok(s)) => Err(format!("codex queue failed ({s})")),
        Ok(Err(e)) => Err(format!("codex queue could not run: {e}")),
        Err(_) => Err("codex queue timed out".into()),
    }
}

/// What one run of the process has said, its times counted from its start.
#[derive(Debug, Default)]
pub struct Seen {
    /// The `consuming` line's `consumer` (`{id, name}`) once it came.
    consumer: Option<Value>,
    parallel: Option<u64>,
    /// Each report claimed and not ended, oldest first: its `claimed` line
    /// without `event`, and when it came.
    held: Vec<(Value, Duration)>,
    /// The last [`ENDED_KEPT`] outcome lines, oldest first, and when each
    /// came.
    ended: VecDeque<(Value, Duration)>,
    /// The last [`STDERR_KEPT`] lines of stderr.
    stderr: VecDeque<String>,
    /// How the process ended (`exit` in a status), once it has.
    exit: Option<Value>,
    /// Why the last claim's notice did not reach the session, when it did
    /// not.
    told_not: Option<String>,
    /// Counts each change to what a status shows.
    changes: u64,
}

impl Seen {
    /// Takes stdout line `line`, which came `at` into the run; the
    /// `claimed` line (without `event`) when it is one. A line that is not
    /// a JSON object of the three kinds is passed over.
    pub fn line(&mut self, line: &str, at: Duration) -> Option<Value> {
        let Ok(Value::Object(mut v)) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        match v.get("event").and_then(Value::as_str) {
            Some("consuming") => {
                self.consumer = v.get("consumer").cloned();
                self.parallel = v.get("parallel").and_then(Value::as_u64);
            }
            Some("claimed") => {
                v.remove("event");
                let v = Value::Object(v);
                self.held.retain(|(h, _)| h["report"] != v["report"]);
                self.held.push((v.clone(), at));
                self.changes += 1;
                return Some(v);
            }
            None if v.contains_key("outcome") => {
                let v = Value::Object(v);
                self.held.retain(|(h, _)| h["report"] != v["report"]);
                self.ended.push_back((v, at));
                while self.ended.len() > ENDED_KEPT {
                    self.ended.pop_front();
                }
            }
            _ => return None,
        }
        self.changes += 1;
        None
    }

    /// Keeps stderr line `line`.
    pub fn stderr(&mut self, line: &str) {
        self.stderr.push_back(line.to_string());
        while self.stderr.len() > STDERR_KEPT {
            self.stderr.pop_front();
        }
    }

    /// The process ended: `exit` is how (its code, or `signal N`).
    pub fn exited(&mut self, exit: Value) {
        self.exit = Some(exit);
        self.changes += 1;
    }

    /// A claim's notice did not reach the session: why.
    fn not_told(&mut self, why: String) {
        self.told_not = Some(why);
        self.changes += 1;
    }

    /// The last lines of stderr, one per line.
    pub fn stderr_tail(&self) -> String {
        self.stderr.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// The name of the consumer it runs as (its ID without one).
    fn consumer_name(&self) -> String {
        let c = self.consumer.as_ref();
        c.and_then(|c| c["name"].as_str().or(c["id"].as_str()))
            .unwrap_or("its consumer")
            .to_string()
    }

    /// Whether report `report` is held.
    fn holds(&self, report: &str) -> bool {
        self.held.iter().any(|(h, _)| h["report"] == report)
    }

    /// The directory of held report `report`.
    fn dir_of(&self, report: &str) -> Option<PathBuf> {
        self.held
            .iter()
            .find(|(h, _)| h["report"] == report)
            .and_then(|(h, _)| h["dir"].as_str())
            .map(PathBuf::from)
    }

    /// The IDs of the reports held, oldest first.
    fn held_ids(&self) -> Vec<Value> {
        self.held.iter().map(|(h, _)| h["report"].clone()).collect()
    }

    /// The status of queue `queue` `now` into the run: `held` with each
    /// report's `held_s`, and `ended` with each outcome's `ended_s` (seconds
    /// since it ended). Once the process has ended nothing is held.
    pub fn status(&self, queue: &str, now: Duration) -> Value {
        let secs = |since: Duration| now.saturating_sub(since).as_secs();
        let running = self.exit.is_none();
        let held: Vec<Value> = if running {
            self.held
                .iter()
                .map(|(h, at)| {
                    let mut h = h.clone();
                    h["held_s"] = json!(secs(*at));
                    h
                })
                .collect()
        } else {
            vec![]
        };
        let ended: Vec<Value> = self
            .ended
            .iter()
            .map(|(e, at)| {
                let mut e = e.clone();
                e["ended_s"] = json!(secs(*at));
                e
            })
            .collect();
        json!({
            "queue": queue,
            "running": running,
            "consumer": self.consumer.clone().unwrap_or(Value::Null),
            "parallel": self.parallel,
            "held": held,
            "ended": ended,
        })
    }
}

/// The `wake` of a running process's status: how a claim reaches the
/// session (`tell`), and, once a notice did not reach it (`told_not`), that
/// nothing does.
pub fn wake(tell: &Tell, told_not: Option<&str>, queue: &str) -> Value {
    let poll = |why: &str| {
        json!({
            "when_idle": false, "via": null, "sure": true, "reason": why,
            "do": format!("Nothing wakes this session when a report is claimed: call queue_consume with queue \"{queue}\" for every report held, and again each time a worker ends, before you end your turn."),
        })
    };
    match (tell, told_not) {
        (Tell::Nothing(why), _) => poll(why),
        (Tell::Codex { .. }, Some(why)) | (Tell::Plugin(_), Some(why)) => poll(why),
        (Tell::Codex { .. }, None) => json!({
            "when_idle": true, "via": "queue", "sure": true,
            "do": "Start nothing: each report claimed wakes this session through codex queue, with its directory and instructions. End your turn when you are done.",
        }),
        (Tell::Plugin(file), None) => json!({
            "when_idle": true, "via": "plugin", "sure": true, "file": file,
            "do": "Start nothing: each report claimed wakes this session through the Clax plugin for opencode, with its directory and instructions. End your turn when you are done.",
        }),
        (Tell::Wait, _) => json!({
            "when_idle": true, "via": "wait", "sure": true,
            "do": format!("Call queue_consume with queue \"{queue}\" and wait: true now, then end your turn: it runs in the background and returns when a report is claimed or one ends. Keep exactly one open."),
        }),
    }
}

/// Writes `{"outcome":"release","note":…}` as `outcome.json` in `dir`
/// atomically (a file of its own in `dir`, then renamed); `false`, writing
/// nothing, when `dir` already has an `outcome.json`.
///
/// # Errors
/// The file system's.
pub fn write_release(dir: &Path, note: Option<&str>) -> std::io::Result<bool> {
    let target = dir.join("outcome.json");
    if target.exists() {
        return Ok(false);
    }
    let mut body = json!({"outcome": "release"});
    if let Some(n) = note {
        body["note"] = json!(n);
    }
    let tmp = dir.join(format!(
        ".outcome.json.{}.tmp",
        clax_core::new_ulid().to_lowercase()
    ));
    std::fs::write(&tmp, body.to_string())?;
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(true)
}

/// What a `queue_consume` call asks of the queue's process.
#[derive(Clone, Debug)]
pub struct Ask {
    /// How to start it, when none runs.
    pub start: Start,
    /// How each claim reaches the session, for a start.
    pub tell: Tell,
    /// Gives this held report back, with the note.
    pub release: Option<(String, Option<String>)>,
    /// Ends consuming.
    pub stop: bool,
    /// Returns once a report is claimed or ends, or the process ends; at
    /// once when that happened since the session's last result.
    pub wait: bool,
    /// The longest a `wait` waits; none: until it returns.
    pub wait_within: Option<Duration>,
}

/// The processes of one shim, by (Clax session ID, queue ID).
#[derive(Clone)]
pub struct Consumers {
    inner: Arc<Inner>,
}

struct Inner {
    exe: PathBuf,
    home: PathBuf,
    port: u16,
    slots: Mutex<BTreeMap<(String, String), Slot>>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Run>>>;

/// One running (or ended, not yet reported) process.
struct Run {
    seen: Arc<Mutex<Seen>>,
    started: Instant,
    /// Bumped at each change to `seen`; kept here so it never closes.
    changed: watch::Sender<u64>,
    /// Its standard input: closing it stops the process.
    stdin: Option<tokio::process::ChildStdin>,
    /// Kills the process.
    kill: Option<oneshot::Sender<()>>,
    tell: Tell,
    /// The `remote` it was started with.
    remote: Option<String>,
    /// [`Seen`]'s `changes` as of the session's last result.
    reported: u64,
    /// A `wait` is open.
    waiting: Arc<AtomicBool>,
}

impl Run {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Its status, with `wake` while it runs: the session's result.
    fn status(&mut self, queue: &str) -> Value {
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        self.reported = seen.changes;
        let mut out = seen.status(queue, self.started.elapsed());
        if out["running"] == true {
            out["wake"] = wake(&self.tell, seen.told_not.as_deref(), queue);
        }
        out
    }

    /// Waits up to `within` until `done` holds of what the process said;
    /// whether it does.
    async fn until(&self, within: Duration, done: impl Fn(&Seen) -> bool) -> bool {
        let mut rx = self.changed.subscribe();
        let seen = self.seen.clone();
        let waited = tokio::time::timeout(
            within,
            rx.wait_for(|_| done(&seen.lock().unwrap_or_else(|e| e.into_inner()))),
        )
        .await;
        matches!(waited, Ok(Ok(_)))
    }

    fn exited(&self) -> bool {
        self.seen().exit.is_some()
    }

    /// Closes its standard input, waits up to `within` for it to exit, and
    /// kills it when it has not; whether it had to be killed.
    async fn end(&mut self, within: Duration) -> bool {
        drop(self.stdin.take());
        if self.until(within, |s| s.exit.is_some()).await {
            return false;
        }
        if let Some(kill) = self.kill.take() {
            let _ = kill.send(());
        }
        self.until(KILL_WAIT, |s| s.exit.is_some()).await;
        true
    }
}

/// `queue_consume`'s error result with `code`.
fn error(code: &str, message: impl Into<String>, extra: Value) -> CallToolResult {
    render::error(code, message, extra)
}

/// The status of no process.
fn none_running(queue: &str) -> Value {
    json!({"queue": queue, "running": false, "held": [], "ended": []})
}

impl Consumers {
    /// Processes of `exe` (this `clax`) on the home at `home`, with
    /// `--port port`.
    pub fn new(exe: PathBuf, home: PathBuf, port: u16) -> Consumers {
        Consumers {
            inner: Arc::new(Inner {
                exe,
                home,
                port,
                slots: Mutex::default(),
            }),
        }
    }

    /// The home its processes run on.
    pub fn home(&self) -> &Path {
        &self.inner.home
    }

    fn slot(&self, session: &str, queue: &str) -> Slot {
        self.inner
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((session.to_string(), queue.to_string()))
            .or_default()
            .clone()
    }

    /// Does what `ask` asks of session `session`'s process for queue
    /// `queue`, and returns its status.
    pub async fn call(
        &self,
        session: &str,
        queue: &str,
        ask: Ask,
    ) -> Result<Value, CallToolResult> {
        let slot = self.slot(session, queue);
        let mut current = slot.lock().await;
        // A process that ended by itself is reported once, then forgotten:
        // the next call starts another.
        if let Some(run) = current.as_mut()
            && run.exited()
        {
            let out = died(run, queue);
            *current = None;
            return Ok(out);
        }
        if ask.stop {
            let Some(mut run) = current.take() else {
                return Ok(none_running(queue));
            };
            let killed = run.end(STOP_WAIT).await;
            let mut out = run.status(queue);
            out["running"] = json!(false);
            if killed {
                out["error"] = json!(format!(
                    "clax queue consume did not stop within {} s and was killed: the reports it held stay claimed until their claims lapse",
                    STOP_WAIT.as_secs()
                ));
            }
            return Ok(out);
        }
        if let Some((report, note)) = &ask.release {
            let Some(run) = current.as_mut() else {
                return Err(error(
                    "not_consuming",
                    format!("this session is not consuming queue {queue}: nothing is held"),
                    json!({"held": []}),
                ));
            };
            let dir = run.seen().dir_of(report);
            let Some(dir) = dir else {
                let ids = run.seen().held_ids();
                return Err(error(
                    "not_held",
                    format!(
                        "report {report} is not held; held: {}",
                        if ids.is_empty() {
                            "none".to_string()
                        } else {
                            ids.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ),
                    json!({"held": ids}),
                ));
            };
            match write_release(&dir, note.as_deref()) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(error(
                        "outcome_written",
                        format!(
                            "report {report} already has an outcome.json: Clax posts that outcome"
                        ),
                        json!({}),
                    ));
                }
                Err(e) => {
                    return Err(error(
                        "file_unwritable",
                        format!("cannot write {}: {e}", dir.join("outcome.json").display()),
                        json!({}),
                    ));
                }
            }
            let report = report.clone();
            run.until(RELEASE_WAIT, move |s| !s.holds(&report) || s.exit.is_some())
                .await;
            return Ok(run.status(queue));
        }
        let mut note = None;
        match current.as_ref() {
            Some(run) => note = differs(&run.seen(), run.remote.as_ref(), &ask.start),
            None => {
                let run = self.start(queue, &ask).map_err(|e| {
                    error(
                        "consume_failed",
                        format!("cannot run clax queue consume: {e}"),
                        json!({}),
                    )
                })?;
                let up = run
                    .until(START_WAIT, |s| s.consumer.is_some() || s.exit.is_some())
                    .await;
                if run.exited() {
                    let seen = run.seen();
                    let why = seen.stderr_tail();
                    let exit = seen.exit.clone().unwrap_or(Value::Null);
                    drop(seen);
                    return Err(error(
                        "consume_failed",
                        if why.is_empty() {
                            format!("clax queue consume exited ({exit}) before consuming")
                        } else {
                            why
                        },
                        json!({"exit": exit}),
                    ));
                }
                if !up {
                    note = Some(format!(
                        "clax queue consume has not said which consumer it runs as within {} s; call again for its status",
                        START_WAIT.as_secs()
                    ));
                }
                *current = Some(run);
            }
        }
        let Some(run) = current.as_mut() else {
            return Ok(none_running(queue));
        };
        if ask.wait {
            // Subscribed before the first look, so no change is missed.
            let mut rx = run.changed.subscribe();
            let (seen, reported) = (run.seen.clone(), run.reported);
            let fresh = move || seen.lock().unwrap_or_else(|e| e.into_inner()).changes != reported;
            if !fresh() {
                let Some(open) = crate::tools::OpenWait::take(&run.waiting) else {
                    let mut out = run.status(queue);
                    out["already_waiting"] = json!(true);
                    return Ok(out);
                };
                // Unlocked while it waits: a release or a stop goes on. A
                // stop drops the sender, which ends it.
                drop(current);
                let waited = async {
                    while !fresh() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                };
                match ask.wait_within {
                    Some(d) => drop(tokio::time::timeout(d, waited).await),
                    None => waited.await,
                }
                drop(open);
                current = slot.lock().await;
                return Ok(match current.as_mut() {
                    None => none_running(queue),
                    Some(run) if run.exited() => {
                        let out = died(run, queue);
                        *current = None;
                        out
                    }
                    Some(run) => run.status(queue),
                });
            }
        }
        let mut out = run.status(queue);
        if let Some(n) = note {
            out["note"] = json!(n);
        }
        Ok(out)
    }

    /// Starts the process for `ask` on queue `queue`, and the tasks that
    /// read its output, tell the session of each claim, and reap it.
    fn start(&self, queue: &str, ask: &Ask) -> std::io::Result<Run> {
        let i = &self.inner;
        let s = &ask.start;
        let mut cmd = tokio::process::Command::new(&i.exe);
        cmd.args(["--json", "--port", &i.port.to_string(), "queue", "consume"])
            .arg(queue)
            .args(["--parallel", &s.parallel.unwrap_or(1).to_string()])
            .arg("--stop-on-eof")
            .args(["--limit", &LIMIT_MINUTES.to_string()]);
        if let Some(r) = &s.remote {
            cmd.args(["--remote", r]);
        }
        if let Some(k) = &s.consumer {
            cmd.arg(format!("--as={k}"));
        }
        for v in UNSET {
            cmd.env_remove(v);
        }
        cmd.env("CLAX_HOME", &i.home)
            .env("CLAX_CHANNEL", "agent")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if let Tell::Plugin(file) = &ask.tell {
            // This run's claims alone.
            private_file(file, true, &i.home)?;
        }
        let mut child = cmd.spawn()?;
        let started = Instant::now();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (changed, _) = watch::channel(0u64);
        let bump = {
            let changed = changed.clone();
            move || changed.send_modify(|n| *n = n.wrapping_add(1))
        };
        let waiting: Arc<AtomicBool> = Arc::default();
        let out = child.stdout.take().map(|o| {
            let (seen, bump, tell, queue, waiting) = (
                seen.clone(),
                bump.clone(),
                ask.tell.clone(),
                queue.to_string(),
                waiting.clone(),
            );
            tokio::spawn(async move {
                let mut lines = BufReader::new(o).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let notice = {
                        let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
                        s.line(&l, started.elapsed())
                            .map(|c| claim_notice(&queue, &s.consumer_name(), &c))
                    };
                    // A claim an open wait returns is not told twice.
                    if let Some(n) = notice
                        && !waiting.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        tell_claim(&tell, n, &seen, &bump);
                    }
                    bump();
                }
            })
        });
        let err = child.stderr.take().map(|e| {
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(e).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    seen.lock().unwrap_or_else(|e| e.into_inner()).stderr(&l);
                }
            })
        });
        let stdin = child.stdin.take();
        let (kill, killed) = oneshot::channel::<()>();
        {
            let seen = seen.clone();
            tokio::spawn(async move {
                let status = tokio::select! {
                    s = child.wait() => s,
                    Ok(()) = killed => {
                        let _ = child.start_kill();
                        child.wait().await
                    }
                };
                // Its last lines first, unless something it left holds the
                // pipes open.
                for task in [out, err].into_iter().flatten() {
                    let _ = tokio::time::timeout(DRAIN_WAIT, task).await;
                }
                seen.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .exited(exit_of(status));
                bump();
            });
        }
        Ok(Run {
            seen,
            started,
            changed,
            stdin,
            kill: Some(kill),
            tell: ask.tell.clone(),
            remote: s.remote.clone(),
            reported: 0,
            waiting,
        })
    }

    /// Ends every process, each within `within` (then killed): for the
    /// shim's exit.
    pub async fn stop_all(&self, within: Duration) {
        let slots: Vec<Slot> =
            std::mem::take(&mut *self.inner.slots.lock().unwrap_or_else(|e| e.into_inner()))
                .into_values()
                .collect();
        let mut ending = tokio::task::JoinSet::new();
        for slot in slots {
            ending.spawn(async move {
                if let Some(mut run) = slot.lock().await.take() {
                    run.end(within).await;
                }
            });
        }
        ending.join_all().await;
    }
}

/// Gives the session `notice` of a claim as `tell` says: `codex queue` in
/// the background, or a line of the plugin's file. A notice that does not
/// reach it is kept as `told_not` (then `bump`ed), which the status's
/// `wake` says.
fn tell_claim(
    tell: &Tell,
    notice: String,
    seen: &Arc<Mutex<Seen>>,
    bump: &(impl Fn() + Clone + Send + 'static),
) {
    let failed = |seen: &Arc<Mutex<Seen>>, why: String| {
        seen.lock().unwrap_or_else(|e| e.into_inner()).not_told(why);
    };
    match tell {
        Tell::Codex { bin, thread, home } => {
            let (bin, thread, home) = (bin.clone(), thread.clone(), home.clone());
            let (seen, bump) = (seen.clone(), bump.clone());
            tokio::spawn(async move {
                if let Err(why) = codex_queue(&bin, &thread, &notice, home.as_deref()).await {
                    failed(&seen, why);
                    bump();
                }
            });
        }
        Tell::Plugin(file) => {
            use std::io::Write as _;
            let wrote = std::fs::OpenOptions::new()
                .append(true)
                .open(file)
                .and_then(|mut f| f.write_all(format!("{notice}\n").as_bytes()));
            if let Err(e) = wrote {
                failed(seen, format!("cannot write {}: {e}", file.display()));
                bump();
            }
        }
        Tell::Wait | Tell::Nothing(_) => {}
    }
}

/// How a process ended, as a status's `exit` says it.
fn exit_of(status: std::io::Result<std::process::ExitStatus>) -> Value {
    use std::os::unix::process::ExitStatusExt;
    match status {
        Ok(s) => match (s.code(), s.signal()) {
            (Some(c), _) => json!(c),
            (None, Some(sig)) => json!(format!("signal {sig}")),
            (None, None) => json!(s.to_string()),
        },
        Err(e) => json!(format!("not reaped: {e}")),
    }
}

/// The status of a process that ended by itself: its status with `exit`
/// and, as `error`, the last lines of its stderr.
fn died(run: &mut Run, queue: &str) -> Value {
    let mut out = run.status(queue);
    let seen = run.seen();
    out["exit"] = seen.exit.clone().unwrap_or(Value::Null);
    let tail = seen.stderr_tail();
    out["error"] = json!(if tail.is_empty() {
        "clax queue consume ended by itself".to_string()
    } else {
        tail
    });
    out
}

/// What a call to a process already running (started with `remote`) asks
/// that it cannot change (another consumer, `parallel` or `remote`), said
/// as the status's `note`.
fn differs(seen: &Seen, remote: Option<&String>, start: &Start) -> Option<String> {
    let consumer = seen.consumer.as_ref();
    let other_consumer = start
        .consumer
        .as_deref()
        .is_some_and(|k| consumer.is_some_and(|c| c["id"] != k && c["name"] != k));
    let other_parallel = start
        .parallel
        .is_some_and(|n| seen.parallel.is_some_and(|p| p != u64::from(n)));
    let other_remote = start.remote.is_some() && start.remote.as_ref() != remote;
    if !other_consumer && !other_parallel && !other_remote {
        return None;
    }
    Some(format!(
        "already consuming as {}, {} at once{}: consumer, parallel and remote change nothing while it runs; call with stop: true first to change them",
        seen.consumer_name(),
        seen.parallel.unwrap_or(1),
        remote.map(|r| format!(" on {r}")).unwrap_or_default()
    ))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn claimed(report: &str) -> String {
        json!({"event": "claimed", "report": report, "url": format!("http://x/{report}"),
            "title": "Total", "dir": format!("/tmp/r-{report}"),
            "instructions": format!("/tmp/r-{report}/instructions.md")})
        .to_string()
    }

    #[test]
    fn the_lines_make_what_is_held_and_what_ended() {
        let mut seen = Seen::default();
        seen.line(
            r#"{"event":"consuming","queue":"Q","consumer":{"id":"K","name":"ci"},"parallel":2}"#,
            S(0),
        );
        let c = seen.line(&claimed("A"), S(1));
        assert_eq!(
            c.unwrap()["dir"],
            "/tmp/r-A",
            "a claimed line is given back"
        );
        seen.line(&claimed("B"), S(5));
        assert_eq!(seen.line("not json", S(6)), None);
        seen.line(r#"{"report":"A","url":"http://x/A","outcome":"fix"}"#, S(8));
        let v = seen.status("Q", S(10));
        assert_eq!(
            v,
            json!({"queue": "Q", "running": true, "consumer": {"id": "K", "name": "ci"},
                "parallel": 2,
                "held": [{"report": "B", "url": "http://x/B", "title": "Total",
                    "dir": "/tmp/r-B", "instructions": "/tmp/r-B/instructions.md", "held_s": 5}],
                "ended": [{"report": "A", "url": "http://x/A", "outcome": "fix", "ended_s": 2}]})
        );
        // The same on every call: ended is the run's, not since the last call.
        assert_eq!(seen.status("Q", S(10))["ended"], v["ended"]);
    }

    #[test]
    fn a_failed_outcome_keeps_why_and_only_the_last_twenty_are_kept() {
        let mut seen = Seen::default();
        for i in 0..25 {
            let r = format!("R{i}");
            seen.line(&claimed(&r), S(i));
            seen.line(
                &json!({"report": r, "url": "u", "outcome": "release", "failed": "no outcome after 60 minutes"}).to_string(),
                S(i),
            );
        }
        let v = seen.status("Q", S(30));
        let ended = v["ended"].as_array().unwrap();
        assert_eq!(ended.len(), 20);
        assert_eq!(ended[0]["report"], "R5");
        assert_eq!(ended[19]["failed"], "no outcome after 60 minutes");
        assert_eq!(v["held"], json!([]));
    }

    #[test]
    fn an_ended_process_holds_nothing_and_keeps_its_last_stderr_lines() {
        let mut seen = Seen::default();
        seen.line(&claimed("A"), S(0));
        for i in 0..30 {
            seen.stderr(&format!("line {i}"));
        }
        seen.exited(json!(130));
        let v = seen.status("Q", S(1));
        assert_eq!(v["running"], false);
        assert_eq!(v["held"], json!([]));
        let tail = seen.stderr_tail();
        assert!(
            tail.starts_with("line 10\n") && tail.ends_with("line 29"),
            "{tail}"
        );
    }

    #[test]
    fn a_running_process_notes_a_consumer_parallel_or_remote_it_cannot_change() {
        let mut seen = Seen::default();
        seen.line(
            r#"{"event":"consuming","queue":"Q","consumer":{"id":"K","name":"ci"},"parallel":1}"#,
            S(0),
        );
        let ask = |consumer: Option<&str>, parallel: Option<u16>| Start {
            consumer: consumer.map(str::to_string),
            parallel,
            ..Start::default()
        };
        assert_eq!(differs(&seen, None, &ask(None, None)), None);
        assert_eq!(differs(&seen, None, &ask(Some("ci"), Some(1))), None);
        assert_eq!(differs(&seen, None, &ask(Some("K"), None)), None);
        let note = differs(&seen, None, &ask(Some("triage"), None)).unwrap();
        assert!(
            note.starts_with("already consuming as ci, 1 at once:"),
            "{note}"
        );
        assert!(differs(&seen, None, &ask(None, Some(3))).is_some());
        let acme = "acme".to_string();
        let on = |remote: &str| Start {
            remote: Some(remote.into()),
            ..Start::default()
        };
        assert_eq!(differs(&seen, Some(&acme), &on("acme")), None);
        assert_eq!(differs(&seen, Some(&acme), &ask(None, None)), None);
        let note = differs(&seen, Some(&acme), &on("other")).unwrap();
        assert!(
            note.starts_with("already consuming as ci, 1 at once on acme:"),
            "{note}"
        );
        assert!(differs(&seen, None, &on("acme")).is_some());
    }

    #[test]
    fn a_claims_notice_names_everything_to_start_a_worker_and_quotes_its_title_safely() {
        let line = json!({"report": "01J9T", "url": "http://localhost:7480/queues/01JQ/01J9T",
            "title": "Invoice \"4821\"\n  total", "dir": "/tmp/clax-report-01j9t",
            "instructions": "/tmp/clax-report-01j9t/instructions.md"});
        assert_eq!(
            claim_notice("01JQ", "ci", &line),
            "[clax] Consumer \"ci\" claimed report 01J9T in queue 01JQ: \"Invoice '4821' total\" (http://localhost:7480/queues/01JQ/01J9T). Its files are in /tmp/clax-report-01j9t: give a worker /tmp/clax-report-01j9t/instructions.md, which says how to work it and to end by writing outcome.json there. Call queue_consume with queue \"01JQ\" for every report held."
        );
    }

    #[test]
    fn claude_code_runs_the_command_in_the_background_and_monitors_its_file() {
        let start = Start {
            remote: Some("acme's".into()),
            consumer: Some("ci".into()),
            parallel: Some(2),
        };
        let w = shell_wake("claude", "/b dir/clax", "01JS", "01JQ", &start);
        let events = events_file("01JS", "01JQ");
        assert!(events.starts_with(std::env::temp_dir()), "{events:?}");
        let events = shell_quote(&events.to_string_lossy());
        assert_eq!(w["via"], "monitor");
        assert_eq!(
            w["consume_command"],
            format!(
                "env -u CLAX_CONSUMER_TOKEN -u CLAX_URL -u CLAX_QUEUE CLAX_CHANNEL=agent '/b dir/clax' --json queue consume '01JQ' --remote 'acme'\\''s' '--as=ci' --parallel 2 --limit 60 > {events}"
            )
        );
        assert_eq!(w["follow_command"], format!("tail -n +1 -F {events}"));
        let d = w["do"].as_str().unwrap();
        assert!(
            d.contains("Bash tool and run_in_background: true")
                && d.contains("Monitor tool (timeout_ms 1800000"),
            "{d}"
        );
        assert!(
            !w["consume_command"]
                .as_str()
                .unwrap()
                .contains("--stop-on-eof")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_made_new_or_must_already_be_this_users_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let file = d.path().join("events");
        private_file(&file, false, d.path()).unwrap();
        assert_eq!(mode(&file), 0o600);
        // Its own file is kept as it is, or emptied when asked.
        std::fs::write(&file, "a line\n").unwrap();
        private_file(&file, false, d.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a line\n");
        private_file(&file, true, d.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
        // A file others can read, and a link to anything, are refused untouched.
        let open = d.path().join("open");
        std::fs::write(&open, "theirs").unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&open, &link).unwrap();
        for p in [&open, &link] {
            let e = private_file(p, true, d.path()).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{p:?}");
        }
        assert_eq!(std::fs::read_to_string(&open).unwrap(), "theirs");
    }

    #[test]
    fn grok_runs_the_command_in_the_background_notified_of_its_json_lines() {
        let w = shell_wake("grok", "/b/clax", "01JS", "01JQ", &Start::default());
        assert_eq!(
            w,
            json!({
                "via": "monitor",
                "consume_command": "env -u CLAX_CONSUMER_TOKEN -u CLAX_URL -u CLAX_QUEUE CLAX_CHANNEL=agent '/b/clax' --json queue consume '01JQ' --parallel 1 --limit 60",
                "do": w["do"].clone(),
            })
        );
        assert!(
            w["do"].as_str().unwrap().starts_with(
                "Start consume_command now as a background shell command, exactly as given, with output notifications for the lines that start with { (notify_on_output with pattern ^\\{;"
            ),
            "{w}"
        );
    }

    #[test]
    fn each_tell_has_its_wake_and_a_notice_that_did_not_reach_says_to_poll() {
        let codex = Tell::Codex {
            bin: "/c".into(),
            thread: "t".into(),
            home: None,
        };
        let plugin = Tell::Plugin("/f".into());
        assert_eq!(
            (
                &wake(&codex, None, "Q")["via"],
                &wake(&codex, None, "Q")["when_idle"]
            ),
            (&json!("queue"), &json!(true))
        );
        assert_eq!(wake(&plugin, None, "Q")["via"], "plugin");
        assert_eq!(wake(&plugin, None, "Q")["file"], "/f");
        assert_eq!(wake(&plugin, Some("no"), "Q")["file"], Value::Null);
        let w = wake(&Tell::Wait, None, "Q");
        assert_eq!(w["via"], "wait");
        assert!(
            w["do"].as_str().unwrap().starts_with(
                "Call queue_consume with queue \"Q\" and wait: true now, then end your turn"
            ),
            "{w}"
        );
        for (tell, told_not, why) in [
            (
                &codex,
                Some("codex queue timed out"),
                "codex queue timed out",
            ),
            (&plugin, Some("cannot write /f"), "cannot write /f"),
            (
                &Tell::Nothing("nothing wakes it".into()),
                None,
                "nothing wakes it",
            ),
        ] {
            let w = wake(tell, told_not, "Q");
            assert_eq!(
                (&w["when_idle"], &w["via"], &w["reason"]),
                (&json!(false), &Value::Null, &json!(why)),
                "{w}"
            );
            assert!(
                w["do"]
                    .as_str()
                    .unwrap()
                    .contains("call queue_consume with queue \"Q\" for every report held, and again each time a worker ends"),
                "{w}"
            );
        }
    }

    fn script(path: &Path, body: &str) -> PathBuf {
        clax_fake_exe::install(path, &format!("#!/bin/sh\n{body}\n"))
    }

    #[test]
    fn codex_is_clax_codex_bin_else_on_path() {
        let d = tempfile::tempdir().unwrap();
        let on_path = script(&d.path().join("codex"), "exit 0");
        let path = std::env::join_paths([d.path()]).unwrap();
        assert_eq!(find_codex(None, Some(&path)), Ok(on_path));
        let named = script(&d.path().join("named"), "exit 0");
        assert_eq!(
            find_codex(Some(named.clone().into()), Some(&path)),
            Ok(named)
        );
        assert_eq!(
            find_codex(Some("".into()), Some(&path)),
            Err("CLAX_CODEX_BIN is set empty".into())
        );
        assert_eq!(
            find_codex(Some("/opt/no/codex".into()), Some(&path)),
            Err("CLAX_CODEX_BIN names /opt/no/codex, which is not an executable file".into())
        );
        let empty = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([empty.path()]).unwrap();
        assert_eq!(
            find_codex(None, Some(&path)),
            Err("codex is not on the Clax tool server's PATH".into())
        );
    }

    #[test]
    fn a_release_is_written_whole_and_never_over_an_outcome() {
        let d = tempfile::tempdir().unwrap();
        assert!(write_release(d.path(), Some("not reproducible here")).unwrap());
        let text = std::fs::read_to_string(d.path().join("outcome.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v,
            json!({"outcome": "release", "note": "not reproducible here"})
        );
        let names: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["outcome.json"], "no temporary file is left");
        assert!(!write_release(d.path(), None).unwrap());
        assert_eq!(
            std::fs::read_to_string(d.path().join("outcome.json")).unwrap(),
            text
        );
        let bare = tempfile::tempdir().unwrap();
        assert!(write_release(bare.path(), None).unwrap());
        let v: Value =
            serde_json::from_slice(&std::fs::read(bare.path().join("outcome.json")).unwrap())
                .unwrap();
        assert_eq!(v, json!({"outcome": "release"}));
    }
}
