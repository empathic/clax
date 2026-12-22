//! The `clax queue consume` processes the stdio shim runs for
//! `queue_consume`: one per (Clax session, queue), started as this same
//! `clax` binary on the shim's home and port, with `--json`, `--stop-on-eof`
//! and `--limit`, and a pipe on its standard input that only
//! the shim holds. Its stdout lines (`consuming`, `claimed`, and each
//! report's outcome line) are kept as [`Seen`], which the tool's status is
//! made from; the last lines of its stderr say why it ended.
//!
//! The process cannot outlive the shim holding claims: closing its standard
//! input stops it as Ctrl-C does (every claim released), and the pipe closes
//! however the shim ends. `stop`, and [`Consumers::stop_all`] when the shim
//! exits, close it and wait for the process, killing it by its handle if it
//! does not end in time.

use crate::render;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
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
}

impl Seen {
    /// Takes stdout line `line`, which came `at` into the run. A line that
    /// is not a JSON object of the three kinds is passed over.
    pub fn line(&mut self, line: &str, at: Duration) {
        let Ok(Value::Object(mut v)) = serde_json::from_str::<Value>(line) else {
            return;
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
                self.held.push((v, at));
            }
            Some(_) => {}
            None if v.contains_key("outcome") => {
                let v = Value::Object(v);
                self.held.retain(|(h, _)| h["report"] != v["report"]);
                self.ended.push_back((v, at));
                while self.ended.len() > ENDED_KEPT {
                    self.ended.pop_front();
                }
            }
            None => {}
        }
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
    }

    /// The last lines of stderr, one per line.
    pub fn stderr_tail(&self) -> String {
        self.stderr.iter().cloned().collect::<Vec<_>>().join("\n")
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
#[derive(Clone, Debug, Default)]
pub struct Ask {
    /// The Clax the queue is on (`--remote`), for a start; none: this one.
    pub remote: Option<String>,
    /// The consumer, by name or ID, for a start.
    pub consumer: Option<String>,
    /// Reports held at once, for a start (default 1).
    pub parallel: Option<u16>,
    /// Gives this held report back, with the note.
    pub release: Option<(String, Option<String>)>,
    /// Ends consuming.
    pub stop: bool,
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
    /// The `remote` it was started with.
    remote: Option<String>,
}

impl Run {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn status(&self, queue: &str) -> Value {
        self.seen().status(queue, self.started.elapsed())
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
    /// `queue`, and returns its status (without `wake`).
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
        if let Some(run) = current.as_ref()
            && run.exited()
        {
            let status = run.status(queue);
            let out = died(&run.seen(), &status);
            *current = None;
            return Ok(out);
        }
        if ask.stop {
            let Some(mut run) = current.take() else {
                return Ok(json!({"queue": queue, "running": false, "held": [], "ended": []}));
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
            let Some(run) = current.as_ref() else {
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
        if let Some(run) = current.as_ref() {
            let mut out = run.status(queue);
            if let Some(n) = differs(&run.seen(), run.remote.as_ref(), &ask) {
                out["note"] = json!(n);
            }
            return Ok(out);
        }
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
        let mut out = run.status(queue);
        if !up {
            out["note"] = json!(format!(
                "clax queue consume has not said which consumer it runs as within {} s; call again for its status",
                START_WAIT.as_secs()
            ));
        }
        *current = Some(run);
        Ok(out)
    }

    /// Starts the process for `ask` on queue `queue`, and the tasks that
    /// read its output and reap it.
    fn start(&self, queue: &str, ask: &Ask) -> std::io::Result<Run> {
        let i = &self.inner;
        let mut cmd = tokio::process::Command::new(&i.exe);
        cmd.args(["--json", "--port", &i.port.to_string(), "queue", "consume"])
            .arg(queue)
            .args(["--parallel", &ask.parallel.unwrap_or(1).to_string()])
            .arg("--stop-on-eof")
            .args(["--limit", &LIMIT_MINUTES.to_string()]);
        if let Some(r) = &ask.remote {
            cmd.args(["--remote", r]);
        }
        if let Some(k) = &ask.consumer {
            cmd.arg(format!("--as={k}"));
        }
        cmd.env("CLAX_HOME", &i.home)
            .env("CLAX_CHANNEL", "agent")
            // The owner's credentials, never a consumer token or an
            // instance named in the shim's environment.
            .env_remove("CLAX_CONSUMER_TOKEN")
            .env_remove("CLAX_URL")
            .env_remove("CLAX_QUEUE")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn()?;
        let started = Instant::now();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (changed, _) = watch::channel(0u64);
        let bump = {
            let changed = changed.clone();
            move || changed.send_modify(|n| *n = n.wrapping_add(1))
        };
        let out = child.stdout.take().map(|o| {
            let (seen, bump) = (seen.clone(), bump.clone());
            tokio::spawn(async move {
                let mut lines = BufReader::new(o).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    seen.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .line(&l, started.elapsed());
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
            remote: ask.remote.clone(),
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

/// The status of a process that ended by itself: `status` with `exit` and,
/// as `error`, the last lines of its stderr.
fn died(seen: &Seen, status: &Value) -> Value {
    let mut out = status.clone();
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
fn differs(seen: &Seen, remote: Option<&String>, ask: &Ask) -> Option<String> {
    let consumer = seen.consumer.as_ref();
    let other_consumer = ask
        .consumer
        .as_deref()
        .is_some_and(|k| consumer.is_some_and(|c| c["id"] != k && c["name"] != k));
    let other_parallel = ask
        .parallel
        .is_some_and(|n| seen.parallel.is_some_and(|p| p != u64::from(n)));
    let other_remote = ask.remote.is_some() && ask.remote.as_ref() != remote;
    if !other_consumer && !other_parallel && !other_remote {
        return None;
    }
    let name = consumer
        .and_then(|c| c["name"].as_str().or(c["id"].as_str()))
        .unwrap_or("its consumer");
    Some(format!(
        "already consuming as {name}, {} at once{}: consumer, parallel and remote change nothing while it runs; call with stop: true first to change them",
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
        seen.line(&claimed("A"), S(1));
        seen.line(&claimed("B"), S(5));
        seen.line("not json", S(6));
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
        let d = died(&seen, &v);
        assert_eq!(
            (d["exit"].clone(), d["error"].clone()),
            (json!(130), json!(tail))
        );
    }

    #[test]
    fn a_running_process_notes_a_consumer_or_parallel_it_cannot_change() {
        let mut seen = Seen::default();
        seen.line(
            r#"{"event":"consuming","queue":"Q","consumer":{"id":"K","name":"ci"},"parallel":1}"#,
            S(0),
        );
        let ask = |consumer: Option<&str>, parallel: Option<u16>| Ask {
            consumer: consumer.map(str::to_string),
            parallel,
            ..Ask::default()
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
        let on = |remote: &str| Ask {
            remote: Some(remote.into()),
            ..Ask::default()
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

    /// A stand-in `clax` in `dir`: it writes its arguments to `dir/args`,
    /// prints the `consuming` line, and exits 130 once its stdin closes.
    fn fake_clax(dir: &Path) -> PathBuf {
        clax_fake_exe::install(
            &dir.join("clax"),
            r#"#!/bin/sh
d="$(dirname "$0")"
printf '%s\n' "$@" > "$d/args"
echo '{"event":"consuming","queue":"Q","consumer":{"id":"K","name":"ci"},"parallel":1}'
cat > /dev/null
exit 130
"#,
        )
    }

    #[tokio::test]
    async fn a_start_names_the_remote_and_the_consumer() {
        let d = tempfile::tempdir().unwrap();
        let consumers = Consumers::new(fake_clax(d.path()), d.path().join("home"), 7480);
        let ask = Ask {
            remote: Some("acme".into()),
            consumer: Some("ci".into()),
            parallel: Some(2),
            ..Ask::default()
        };
        let v = consumers.call("S", "Q", ask).await.unwrap();
        assert_eq!(v["running"], true, "{v}");
        let args = std::fs::read_to_string(d.path().join("args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--json",
                "--port",
                "7480",
                "queue",
                "consume",
                "Q",
                "--parallel",
                "2",
                "--stop-on-eof",
                "--limit",
                "60",
                "--remote",
                "acme",
                "--as=ci"
            ]
        );
        let stopped = consumers
            .call(
                "S",
                "Q",
                Ask {
                    stop: true,
                    ..Ask::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(stopped["running"], false, "{stopped}");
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
