//! `clax queue consume`: runs as one of a queue's consumers, working each
//! report it is offered with a harness run once without a person (`--agent`)
//! or with any program (`--exec`), or with neither handing its directory
//! off on stdout to be worked elsewhere, and posting the outcome written
//! there. `--parallel` holds several reports at once.
//!
//! It reaches the instance through the consumer's token and the instance's
//! URL, with no daemon; or with the person's own credentials: the local
//! daemon, a `clax connect` connection, or a `clax remote` sign-in.

use super::consumers::{list, pick};
use super::{QueueArg, check_id, queue_id};
use crate::client::Client;
use crate::remote::Refused;
use crate::term;
use anyhow::{Context, anyhow, bail};
use clax_core::Home;
use clax_core::queue::CONSUMER_TOKEN_PREFIX;
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The prompt: its fixed part, then from [`PROCEDURE`] the default
/// procedure.
const PROMPT: &str = include_str!("consume.prompt.md");
/// Where the default procedure starts in [`PROMPT`].
const PROCEDURE: &str = "## How to work it";
/// What `--pr` adds after the procedure.
const PR: &str =
    "Push the branch, open a pull request for it, and give its link as the fix's `url`.";
/// Seconds each `next` waits on the instance.
const WAIT_SECS: u64 = 50;
/// The largest clip read.
const MAX_CLIP_BYTES: usize = 16 * 1024 * 1024;

#[derive(clap::Args)]
pub struct ConsumeArgs {
    /// The queue's ID (default: --queue, else CLAX_QUEUE).
    #[arg(value_name = "QUEUE")]
    pub queue_id: Option<String>,
    #[command(flatten)]
    pub queue: QueueArg,
    /// The consumer to run, by name or ID (default: the queue's only one).
    #[arg(long = "as", value_name = "CONSUMER")]
    pub consumer: Option<String>,
    /// The consumer's token, for a machine with no Clax sign-in (needs
    /// --url).
    #[arg(long, env = "CLAX_CONSUMER_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// The instance's URL, with --token.
    #[arg(long, env = "CLAX_URL")]
    pub url: Option<String>,
    /// The public Clax the queue is on, signed in to with `clax remote
    /// add` (its name or origin).
    #[arg(long, value_name = "NAME", conflicts_with = "token")]
    pub remote: Option<String>,
    /// Work this report, then exit.
    #[arg(long, value_name = "ID", conflicts_with = "once")]
    pub report: Option<String>,
    /// Work the next report offered, then exit.
    #[arg(long)]
    pub once: bool,
    /// Hold and work up to N reports at once.
    #[arg(
        long,
        value_name = "N",
        default_value_t = 1,
        value_parser = clap::value_parser!(u16).range(1..),
        conflicts_with_all = ["report", "once"]
    )]
    pub parallel: u16,
    /// A file whose text replaces the default procedure.
    #[arg(long, value_name = "FILE")]
    pub prompt: Option<PathBuf>,
    /// A file whose text is appended to the prompt.
    #[arg(long, value_name = "FILE")]
    pub instructions: Option<PathBuf>,
    /// Ask the agent to push its branch, open a pull request and return
    /// its link with the fix.
    #[arg(long)]
    pub pr: bool,
    /// Print the prompt these flags make, and exit.
    #[arg(long)]
    pub print_prompt: bool,
    /// The harness that works each report. With neither --agent nor
    /// --exec, no worker runs: each report's directory is printed on
    /// stdout, and its outcome.json awaited there.
    #[arg(long, value_enum)]
    pub agent: Option<Agent>,
    /// A program that works each report in place of a harness: it is run
    /// with the arguments after `--`, then the prompt.
    #[arg(long, value_name = "PROGRAM", conflicts_with = "agent")]
    pub exec: Option<OsString>,
    /// Let the harness edit files and run commands without asking, as it
    /// must to fix a report and write its outcome (needs --agent).
    #[arg(long)]
    pub allow_edits: bool,
    /// Seconds between renewals of the claim while a report is worked.
    #[arg(long, hide = true, default_value_t = 120)]
    pub renew_secs: u64,
    /// The agent session each claim is made for: the instance tells it of
    /// each one, as a comment sent to it reaches it, while it is a live
    /// session of a member of the queue.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,
    /// Stop as Ctrl-C does once standard input closes: for a process that
    /// starts this one with a pipe, so it cannot outlive it holding claims.
    #[arg(long)]
    pub stop_on_eof: bool,
    /// Release a report held this many minutes with no outcome, as a
    /// failed run is (a worker is stopped first). No limit by default.
    #[arg(
        long,
        value_name = "MINUTES",
        value_parser = clap::value_parser!(u64).range(1..),
        conflicts_with = "limit_secs"
    )]
    pub limit: Option<u64>,
    /// --limit in seconds.
    #[arg(long, hide = true, value_name = "SECS")]
    pub limit_secs: Option<u64>,
    /// Arguments for the harness or program, after `--`.
    #[arg(last = true, value_name = "ARGS")]
    pub worker_args: Vec<String>,
}

/// A harness that works a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Agent {
    Claude,
    Codex,
    Pi,
    Grok,
    Antigravity,
}

impl Agent {
    fn program(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Pi => "pi",
            Agent::Grok => "grok",
            Agent::Antigravity => "agy",
        }
    }

    fn display(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Pi => "Pi",
            Agent::Grok => "Grok Build",
            Agent::Antigravity => "Antigravity",
        }
    }

    /// The options `--allow-edits` passes: the narrowest of the harness's
    /// own that let a run without a person edit files anywhere, run
    /// commands and commit (Pi asks nothing).
    fn edit_options(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &[
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                "Bash,Read,Edit,Write",
            ],
            Agent::Codex => &["--sandbox", "danger-full-access"],
            Agent::Pi => &[],
            Agent::Grok => &["--always-approve"],
            Agent::Antigravity => &["--dangerously-skip-permissions"],
        }
    }

    /// The harness's own options that set what it may do without asking:
    /// with one of them among the arguments after `--`, `--allow-edits`
    /// adds nothing.
    fn permission_options(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &[
                "--permission-mode",
                "--dangerously-skip-permissions",
                "--allowedTools",
                "--allowed-tools",
            ],
            Agent::Codex => &[
                "-s",
                "--sandbox",
                "--dangerously-bypass-approvals-and-sandbox",
                "--approve-for-me",
            ],
            Agent::Pi => &[],
            Agent::Grok => &[
                "--always-approve",
                "--permission-mode",
                "--allow",
                "--allowedTools",
                "--allowed-tools",
            ],
            Agent::Antigravity => &["--mode", "--dangerously-skip-permissions"],
        }
    }
}

/// Whether `args` holds one of the options `names`, alone or as
/// `name=value`.
fn has_option(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|a| {
        names.iter().any(|n| {
            a.strip_prefix(n)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        })
    })
}

/// What works each report: a harness, or the program `--exec` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Worker {
    Agent(Agent),
    Exec(OsString),
}

impl Worker {
    fn program(&self) -> &OsStr {
        match self {
            Worker::Agent(a) => OsStr::new(a.program()),
            Worker::Exec(p) => p,
        }
    }

    /// The name messages give it: its program's file name.
    fn name(&self) -> String {
        let p = Path::new(self.program());
        p.file_name()
            .unwrap_or(p.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    /// The arguments of one run on `prompt` for the report whose files are
    /// in `dir`, with `extra` arguments: a harness runs once without a
    /// person, with `dir` added to the directories it may use (Pi uses
    /// any), and with `allow_edits` its [`Agent::edit_options`] unless
    /// `extra` sets its permissions; Claude Code streams its steps as JSON
    /// unless `extra` names an output format. A program gets `extra`, then
    /// the prompt.
    pub fn args(
        &self,
        prompt: &str,
        dir: &Path,
        extra: &[String],
        allow_edits: bool,
    ) -> Vec<OsString> {
        let mut out: Vec<OsString> = match self {
            Worker::Agent(Agent::Codex) => vec!["exec".into(), "--add-dir".into(), dir.into()],
            Worker::Agent(Agent::Pi) | Worker::Exec(_) => vec![],
            Worker::Agent(_) => vec!["--add-dir".into(), dir.into()],
        };
        if let Worker::Agent(a) = self
            && allow_edits
            && !has_option(extra, a.permission_options())
        {
            out.extend(a.edit_options().iter().map(OsString::from));
        }
        if self.streams(extra) {
            out.extend(["--output-format", "stream-json", "--verbose"].map(OsString::from));
        }
        let extra = extra.iter().map(OsString::from);
        match self {
            Worker::Agent(Agent::Claude | Agent::Grok | Agent::Antigravity) => {
                out.extend(["-p".into(), prompt.into()]);
                out.extend(extra);
            }
            Worker::Agent(Agent::Pi) => {
                out.push("-p".into());
                out.extend(extra);
                out.push(prompt.into());
            }
            Worker::Agent(Agent::Codex) | Worker::Exec(_) => {
                out.extend(extra);
                out.push(prompt.into());
            }
        }
        out
    }

    /// Whether its output is Claude Code's `stream-json`, shown as
    /// [`claude_step`] lines: Claude Code's, unless `extra` names an
    /// output format.
    fn streams(&self, extra: &[String]) -> bool {
        *self == Worker::Agent(Agent::Claude) && !has_option(extra, &["--output-format"])
    }

    /// Whether a run may stop at a permission prompt nobody answers: a
    /// harness that asks before edits, run without `allow_edits` or a
    /// permission option of its own in `extra`.
    fn gated(&self, allow_edits: bool, extra: &[String]) -> bool {
        match self {
            Worker::Agent(a) => {
                !a.edit_options().is_empty()
                    && !allow_edits
                    && !has_option(extra, a.permission_options())
            }
            Worker::Exec(_) => false,
        }
    }
}

/// The longest step line shown, in characters.
const STEP_CHARS: usize = 120;

/// The line one line of Claude Code's `stream-json` output shows: each
/// tool it calls and its text, and how a run that failed or was refused a
/// tool ended; `None` for anything else. Paths under one of `bases` are
/// shown relative to it. A line that is not JSON is shown as it is.
pub fn claude_step(line: &str, bases: &[&Path]) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Some(one_line(line));
    };
    let shown = match v["type"].as_str()? {
        "assistant" => v["message"]["content"]
            .as_array()?
            .iter()
            .filter_map(|b| match b["type"].as_str()? {
                "text" => Some(b["text"].as_str()?.to_string()),
                "tool_use" => Some(tool_step(b["name"].as_str()?, &b["input"], bases)),
                _ => None,
            })
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("; "),
        "result" => result_step(&v)?,
        _ => return None,
    };
    (!shown.is_empty()).then(|| one_line(&shown))
}

fn tool_step(name: &str, input: &Value, bases: &[&Path]) -> String {
    let path = |key: &str| input[key].as_str().map(|p| relative(p, bases));
    let text = |key: &str| input[key].as_str().map(str::to_string);
    let step = match name {
        "Read" => path("file_path").map(|p| format!("reading {p}")),
        "Edit" | "MultiEdit" => path("file_path").map(|p| format!("editing {p}")),
        "NotebookEdit" => path("notebook_path").map(|p| format!("editing {p}")),
        "Write" => path("file_path").map(|p| format!("writing {p}")),
        "Bash" => text("command").map(|c| format!("running: {c}")),
        "Grep" | "Glob" => text("pattern").map(|p| format!("searching for {p}")),
        "WebFetch" => text("url").map(|u| format!("fetching {u}")),
        "Task" | "Agent" => text("description").map(|d| format!("starting a subagent: {d}")),
        _ => None,
    };
    step.unwrap_or_else(|| format!("using {name}"))
}

fn result_step(v: &Value) -> Option<String> {
    let mut out = Vec::new();
    if v["is_error"] == true {
        let why = v["errors"]
            .as_array()
            .and_then(|e| e.first())
            .and_then(Value::as_str)
            .or(v["result"].as_str())
            .or(v["subtype"].as_str())
            .unwrap_or("an error");
        out.push(format!("stopped: {why}"));
    }
    let mut denied: Vec<&str> = Vec::new();
    for d in v["permission_denials"].as_array().into_iter().flatten() {
        if let Some(t) = d["tool_name"].as_str()
            && !denied.contains(&t)
        {
            denied.push(t);
        }
    }
    if !denied.is_empty() {
        out.push(format!("not allowed: {}", denied.join(", ")));
    }
    (!out.is_empty()).then(|| out.join("; "))
}

/// `path` relative to the first of `bases` it is under, else as it is.
fn relative(path: &str, bases: &[&Path]) -> String {
    bases
        .iter()
        .find_map(|b| {
            Path::new(path)
                .strip_prefix(b)
                .ok()
                .filter(|r| !r.as_os_str().is_empty())
        })
        .map_or_else(|| path.to_string(), |r| r.to_string_lossy().into_owned())
}

/// `raw` on one line, safe to print, its spaces collapsed, at most
/// [`STEP_CHARS`] long.
fn one_line(raw: &str) -> String {
    let flat = term::clean_line(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() <= STEP_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(STEP_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// What the prompt is made of: the procedure (`None`: the default), the
/// instructions appended, and whether to open a pull request.
pub struct Plan {
    pub procedure: Option<String>,
    pub instructions: Option<String>,
    pub pr: bool,
}

/// The prompt `plan` makes for report `report` of queue `queue`, whose
/// files are in `dir`.
pub fn prompt(plan: &Plan, queue: &str, report: &str, dir: &str) -> String {
    let at = PROMPT.find(PROCEDURE).unwrap_or(PROMPT.len());
    let (fixed, default) = PROMPT.split_at(at);
    let fixed = fixed
        .replace("{queue}", queue)
        .replace("{report}", report)
        .replace("{dir}", dir);
    let mut out = fixed.trim_end().to_string();
    out.push_str("\n\n");
    let procedure = plan.procedure.as_deref().unwrap_or(default);
    out.push_str(procedure.trim());
    out.push('\n');
    if plan.pr {
        out.push('\n');
        out.push_str(PR);
        out.push('\n');
    }
    if let Some(i) = plan
        .instructions
        .as_deref()
        .filter(|i| !i.trim().is_empty())
    {
        out.push('\n');
        out.push_str(i.trim());
        out.push('\n');
    }
    out
}

/// What the agent's `outcome.json` says.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase", deny_unknown_fields)]
pub enum Outcome {
    Fix {
        summary: String,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        verify_url: Option<String>,
    },
    Reply {
        body: String,
    },
    Release {
        #[serde(default)]
        note: Option<String>,
    },
}

/// How a run ended: the agent's outcome, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    Outcome(Outcome),
    Failed(String),
}

/// How a run of `who` that exited `status` ended, with its outcome file's
/// text `file` (`None`: no file); `gated`: it ran without leave to edit
/// files, as [`Worker::gated`] says.
pub fn ended(
    who: &str,
    status: Result<ExitStatus, String>,
    file: Option<String>,
    gated: bool,
) -> Ended {
    match status {
        Err(e) => return Ended::Failed(format!("{who} did not run: {e}")),
        Ok(s) if !s.success() => return Ended::Failed(format!("{who} {s}")),
        Ok(_) => {}
    }
    let Some(text) = file else {
        return Ended::Failed(if gated {
            format!(
                "{who} wrote no outcome.json, and ran without --allow-edits, which may have kept it from writing one"
            )
        } else {
            format!("{who} wrote no outcome.json")
        });
    };
    outcome_of(&text)
}

/// What an `outcome.json` whose text is `text` says: its outcome, or why
/// it is none.
pub fn outcome_of(text: &str) -> Ended {
    match serde_json::from_str::<Outcome>(text) {
        Ok(Outcome::Fix { summary, .. }) if summary.trim().is_empty() => {
            Ended::Failed("outcome.json's fix has no summary".into())
        }
        Ok(Outcome::Reply { body }) if body.trim().is_empty() => {
            Ended::Failed("outcome.json's reply has no body".into())
        }
        Ok(o) => Ended::Outcome(o),
        Err(e) => Ended::Failed(format!("outcome.json is not an outcome: {e}")),
    }
}

/// What one look at a report's `outcome.json` finds, while something
/// outside this process writes it.
#[derive(Debug, PartialEq, Eq)]
pub enum Look {
    /// No file yet, or one still being written.
    Waiting,
    /// The file's text, as final.
    Done(String),
}

/// What the file's bytes `now` (`None`: no file) mean after `before`,
/// its bytes at the look before: JSON is done; bytes that are not JSON
/// are still being written, unless they are unchanged since the look
/// before, when they are done (and fail as an outcome).
pub fn look(now: Option<&[u8]>, before: Option<&[u8]>) -> Look {
    let Some(now) = now else {
        return Look::Waiting;
    };
    if serde_json::from_slice::<Value>(now).is_ok() || before == Some(now) {
        Look::Done(String::from_utf8_lossy(now).into_owned())
    } else {
        Look::Waiting
    }
}

/// The consumer calls that post `e` under the lease of `fence`, in order:
/// each call's path below the report and its body. A reply is posted, then
/// the claim released.
pub fn calls(e: &Ended, fence: u64) -> Vec<(&'static str, Value)> {
    let mut out = posts(e);
    for (_, b) in &mut out {
        b["fence"] = json!(fence);
    }
    out
}

fn posts(e: &Ended) -> Vec<(&'static str, Value)> {
    match e {
        Ended::Outcome(Outcome::Fix {
            summary,
            url,
            verify_url,
        }) => {
            let mut b = json!({"summary": summary});
            let given = |u: &Option<String>| u.clone().filter(|u| !u.trim().is_empty());
            if let Some(u) = given(url) {
                b["url"] = json!(u);
            }
            if let Some(u) = given(verify_url) {
                b["verify_url"] = json!(u);
            }
            vec![("/fix", b)]
        }
        Ended::Outcome(Outcome::Reply { body }) => {
            vec![
                ("/comments", json!({"body": body})),
                ("/release", json!({})),
            ]
        }
        Ended::Outcome(Outcome::Release { note }) => match note {
            Some(n) => vec![("/release", json!({"note": n}))],
            None => vec![("/release", json!({}))],
        },
        Ended::Failed(why) => vec![(
            "/release",
            json!({"note": format!("clax queue consume: {why}")}),
        )],
    }
}

/// The word an outcome line starts with.
fn label(e: &Ended) -> String {
    match e {
        Ended::Outcome(Outcome::Fix { .. }) => "fix proposed".into(),
        Ended::Outcome(Outcome::Reply { .. }) => "replied".into(),
        Ended::Outcome(Outcome::Release { .. }) => "released".into(),
        Ended::Failed(why) => format!("released ({why})"),
    }
}

/// The two IDs a consumer's token names: `cxk_<queue ID>.<consumer
/// ID>.<secret>`.
fn token_ids(token: &str) -> Option<(String, String)> {
    let mut parts = token.strip_prefix(CONSUMER_TOKEN_PREFIX)?.splitn(3, '.');
    let (q, k, _) = (parts.next()?, parts.next()?, parts.next()?);
    (clax_core::is_ulid(q) && clax_core::is_ulid(k)).then(|| (q.to_string(), k.to_string()))
}

/// A `method` call of `path` on `c` with `body`, its JSON answer;
/// `timeout` for this call alone.
fn call(
    c: &Client,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    timeout: Option<Duration>,
) -> anyhow::Result<Value> {
    c.request_with(method, path, body, timeout, &[])
}

/// The consumer this run is; its name is not known to a token's run.
struct Consumer {
    queue: String,
    id: String,
    name: Option<String>,
}

impl Consumer {
    /// How status lines name it.
    fn shown(&self) -> String {
        match &self.name {
            Some(n) => format!("\"{}\"", term::clean_line(n)),
            None => format!("consumer {}", self.id),
        }
    }

    fn at(&self, tail: &str) -> String {
        format!("/api/queues/{}/consumers/{}{tail}", self.queue, self.id)
    }

    fn report(&self, tid: &str, tail: &str) -> String {
        self.at(&format!("/reports/{tid}{tail}"))
    }
}

/// The client of the consumer's instance and the consumer `a` names.
fn open(cli: &crate::Cli, home: &Home, a: &ConsumeArgs) -> anyhow::Result<(Client, Consumer)> {
    let named_queue = match a.queue_id.as_deref().filter(|s| !s.is_empty()) {
        Some(q) => Some(q.to_string()),
        None => a.queue.queue.clone().filter(|s| !s.is_empty()),
    };
    if let Some(token) = a.token.as_deref().filter(|t| !t.is_empty()) {
        let Some((queue, id)) = token_ids(token) else {
            bail!("invalid_args: that is not a consumer's token (cxk_…)");
        };
        let Some(url) = a.url.as_deref().filter(|u| !u.is_empty()) else {
            bail!("a consumer's token needs its instance's URL: pass --url or set CLAX_URL");
        };
        if named_queue.as_deref().is_some_and(|q| q != queue) {
            bail!("that token is a consumer of queue {queue}, not of the queue named");
        }
        if a.consumer.as_deref().is_some_and(|k| k != id) {
            bail!(
                "--as names a consumer to run with your own credentials; a token is its own consumer's"
            );
        }
        let k = Consumer {
            queue,
            id,
            name: None,
        };
        return Ok((Client::for_instance(url, token), k));
    }
    let queue = queue_id(&QueueArg { queue: named_queue })?;
    let conn = match &a.remote {
        Some(name) => {
            let st = clax_store::Store::open(home)?;
            let r = st.find_remote(name)?.ok_or_else(|| {
                anyhow!(
                    "no public Clax named {}: `clax remote list` lists them",
                    term::clean_line(name)
                )
            })?;
            let token = st.remote_token(&r.id)?.ok_or_else(|| {
                anyhow!(
                    "this Clax is not signed in to {}: `clax remote add {}` signs it in",
                    term::clean_line(&r.name),
                    term::clean_line(&r.origin)
                )
            })?;
            Client::for_instance(&r.origin, token.expose())
        }
        None => Client::connect(home, cli.port_for(home)?)?,
    };
    let all = list(|p| conn.get(p), &queue)?;
    let k = pick(&all, a.consumer.as_deref())?;
    let id = k["id"].as_str().unwrap_or_default().to_string();
    let name = k["name"].as_str().map(str::to_string);
    Ok((conn, Consumer { queue, id, name }))
}

/// `w`'s run on `prompt` for the report whose files are in `dir`: in the
/// current directory, with `dir` named in `CLAX_REPORT_DIR`, no consumer
/// token in its environment, and its output on stderr, or piped when it
/// [streams](Worker::streams).
fn command(r: &Run, w: &Worker, prompt: &str, dir: &Path) -> anyhow::Result<Command> {
    use std::os::fd::AsFd;
    let mut c = Command::new(w.program());
    c.args(w.args(prompt, dir, &r.extra, r.allow_edits))
        .env("CLAX_REPORT_DIR", dir)
        .env_remove("CLAX_CONSUMER_TOKEN")
        .stdin(Stdio::null());
    if w.streams(&r.extra) {
        c.stdout(Stdio::piped());
    } else {
        c.stdout(Stdio::from(std::io::stderr().as_fd().try_clone_to_owned()?));
    }
    Ok(c)
}

/// Shows each line of Claude Code's `stream-json` on `out` as its
/// [`claude_step`] on stderr, after `tag`, until `out` closes; the
/// receiver hears when it has.
fn show_steps(out: std::process::ChildStdout, dir: &Path, tag: &str) -> mpsc::Receiver<()> {
    use std::io::BufRead;
    let dir = dir.to_path_buf();
    let tag = tag.to_string();
    let cwd = std::env::current_dir().unwrap_or_default();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let bases = [dir.as_path(), cwd.as_path()];
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(step) = claude_step(&line, &bases) {
                eprintln!("{tag}  {step}");
            }
        }
        let _ = done.send(());
    });
    finished
}

/// `d` as status lines show it: `45s`, `2m`, `1h05m`.
fn took(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        _ => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
    }
}

/// The tag each stderr line about report `tid` starts with when several
/// are worked at once (`parallel`): the last six characters of its ID.
fn tag(tid: &str, parallel: bool) -> String {
    if !parallel {
        return String::new();
    }
    let skip = tid.chars().count().saturating_sub(6);
    let tail: String = tid.chars().skip(skip).collect();
    format!("[{}] ", term::clean_line(&tail))
}

/// Whether `bin` names a file that can run: as a path, or found on `PATH`.
fn runnable(bin: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let p = Path::new(bin);
    if p.components().count() > 1 {
        return runs(p);
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| runs(&d.join(p))))
}

/// What a wait on a report hears: its worker's exit, or a stop (Ctrl-C,
/// SIGTERM, or with `--stop-on-eof` the end of standard input).
enum Heard {
    Exited(std::io::Result<ExitStatus>),
    Interrupted,
}

/// The reports this process holds, and how a stop ([`listen`]) reaches the
/// waits on them. A report is held from just before its claim until its
/// outcome line is printed. Once stopping (Ctrl-C, SIGTERM, the end of
/// standard input with `--stop-on-eof`, or an error working another
/// report), nothing more is taken and every wait listening hears
/// [`Heard::Interrupted`].
#[derive(Default)]
struct Hands {
    state: Mutex<Held>,
    idle: Condvar,
}

#[derive(Default)]
struct Held {
    stopping: bool,
    count: usize,
    next_key: u64,
    listening: Vec<(u64, Sender<Heard>)>,
}

impl Hands {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Holds one more report; `false` once stopping.
    fn take(&self) -> bool {
        let mut s = self.lock();
        if s.stopping {
            return false;
        }
        s.count += 1;
        true
    }

    /// Lets a report go; how many are still held.
    fn put(&self) -> usize {
        let mut s = self.lock();
        s.count = s.count.saturating_sub(1);
        if s.count == 0 {
            self.idle.notify_all();
        }
        s.count
    }

    /// Sends each stop to `tx` until [`Hands::unlisten`] with the key
    /// returned; `None` once stopping.
    fn listen(&self, tx: Sender<Heard>) -> Option<u64> {
        let mut s = self.lock();
        if s.stopping {
            return None;
        }
        let key = s.next_key;
        s.next_key += 1;
        s.listening.push((key, tx));
        Some(key)
    }

    fn unlisten(&self, key: u64) {
        self.lock().listening.retain(|(k, _)| *k != key);
    }

    fn stopping(&self) -> bool {
        self.lock().stopping
    }

    /// Stops, telling every wait listening the first time; whether no
    /// report is held.
    fn stop(&self) -> bool {
        self.stop_telling(false)
    }

    /// A stop from [`listen`]: stops, and tells every wait listening, again
    /// at each one (a worker being stopped is then killed); whether no report
    /// is held.
    fn interrupt(&self) -> bool {
        self.stop_telling(true)
    }

    fn stop_telling(&self, again: bool) -> bool {
        let mut s = self.lock();
        if !s.stopping || again {
            for (_, tx) in &s.listening {
                let _ = tx.send(Heard::Interrupted);
            }
        }
        s.stopping = true;
        s.count == 0
    }

    /// Returns once no report is held.
    fn wait_idle(&self) {
        let mut s = self.lock();
        while s.count > 0 {
            s = self.idle.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Listens from now on for Ctrl-C and SIGTERM, and with `eof` for the end
/// of standard input: each interrupts `hands` ([`Hands::interrupt`]), and
/// ends the process (130) when it holds no report.
fn listen(hands: Arc<Hands>, eof: bool) {
    let stop = move || {
        if hands.interrupt() {
            std::process::exit(130);
        }
    };
    if eof {
        let stop = stop.clone();
        std::thread::spawn(move || {
            // Whatever is written is passed over: only its end matters.
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            stop();
        });
    }
    let (ready, listening) = mpsc::channel();
    std::thread::spawn(move || {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = ready.send(());
            return;
        };
        let signals = {
            let _g = rt.enter();
            (
                signal(SignalKind::interrupt()),
                signal(SignalKind::terminate()),
            )
        };
        let _ = ready.send(());
        let (Ok(mut int), Ok(mut term)) = signals else {
            return;
        };
        while rt
            .block_on(async {
                tokio::select! {
                    s = int.recv() => s,
                    s = term.recv() => s,
                }
            })
            .is_some()
        {
            stop();
        }
    });
    let _ = listening.recv();
}

/// The run was interrupted: the report's worker, if any, was stopped and
/// its claim released, and that was said on stderr.
#[derive(Debug)]
struct Interrupted;

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "interrupted")
    }
}

impl std::error::Error for Interrupted {}

/// A new directory for report `tid`'s files.
fn fresh_dir(tid: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "clax-report-{tid}-{}",
        clax_core::new_ulid().to_lowercase()
    ));
    std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
    Ok(dir)
}

/// Writes report `r`'s files into `dir`: `report.json`, and `clip.png` and
/// `diagnostics.jsonl` when it has them.
fn write_files(c: &Client, k: &Consumer, r: &Value, dir: &Path) -> anyhow::Result<()> {
    let tid = r["id"].as_str().unwrap_or_default();
    std::fs::write(dir.join("report.json"), serde_json::to_vec_pretty(r)?)?;
    if r["has_clip"] == true {
        let (_, png) = c.get_bytes_with(&k.report(tid, "/clip"), &[], MAX_CLIP_BYTES)?;
        std::fs::write(dir.join("clip.png"), png)?;
    }
    let lines = c.get(&k.report(tid, "/diagnostics"))?["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !lines.is_empty() {
        let mut out = String::new();
        for l in &lines {
            out.push_str(&serde_json::to_string(l)?);
            out.push('\n');
        }
        std::fs::write(dir.join("diagnostics.jsonl"), out)?;
    }
    Ok(())
}

/// How working a report ended: an outcome posted, or the claim lost while
/// it was worked (its worker was stopped, and nothing posted).
enum Worked {
    Posted(Ended),
    Lost(String),
}

/// Whether `e` is the instance's refusal of a claim or a lease for good:
/// taken, lost, never held, or no longer the consumer's to see.
fn gone(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Refused>()
        .is_some_and(|r| matches!(r.status, 401 | 404 | 409))
}

/// What every report is worked with, shared by the threads that work
/// them.
struct Run {
    c: Client,
    k: Consumer,
    /// `None`: no worker runs; each report is handed off on stdout.
    worker: Option<Worker>,
    plan: Plan,
    extra: Vec<String>,
    allow_edits: bool,
    renew_every: Duration,
    /// How long a report is held with no outcome before it is released.
    limit: Option<Duration>,
    /// The agent session each claim is made for (`--session`).
    session: Option<String>,
    /// The one report to work (`--report`): a refused claim is an error.
    report: Option<String>,
    once: bool,
    /// Several reports are worked at once: stderr lines about one are
    /// [tagged](tag).
    parallel: bool,
    json: bool,
    hands: Arc<Hands>,
}

/// Works report `tid`: claims it, writes its files, has it worked while
/// renewing the claim, and posts the outcome. `None` when the claim is
/// refused (another process or thread of the consumer took it).
///
/// # Errors
/// A refused call, a file that cannot be written, a worker that does not
/// start (the claim released to retry), or [`Interrupted`].
fn work(r: &Run, tid: &str) -> anyhow::Result<Option<Worked>> {
    let body = match &r.session {
        Some(sid) => json!({"session": sid}),
        None => json!({}),
    };
    let lease = match r.c.post(&r.k.report(tid, "/claim"), &body) {
        Ok(l) => l,
        Err(e) if r.report.is_none() && gone(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let fence = lease["fence"].as_u64().unwrap_or_default();
    let tag = tag(tid, r.parallel);
    if let Some(sid) = &r.session
        && lease["told"] != true
    {
        eprintln!(
            "{tag}clax queue consume: session {sid} was not told of the claim: it is not a live session of a member of the queue"
        );
    }
    let title = lease["report"]["artifact"]["title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .map_or_else(
            || tid.to_string(),
            |t| format!("\"{}\"", term::clean_line(t)),
        );
    eprintln!(
        "{tag}claimed {title}: {}",
        term::clean_line(&report_url(&r.c, &r.k, tid))
    );
    let dir = fresh_dir(tid)?;
    let worked = run_on(r, tid, &lease["report"], fence, &dir, &tag);
    let _ = std::fs::remove_dir_all(&dir);
    worked.map(Some)
}

/// Report `tid`'s page, for a person.
fn report_url(c: &Client, k: &Consumer, tid: &str) -> String {
    c.browser_url(&format!("/queues/{}/{tid}", k.queue))
}

fn run_on(
    r: &Run,
    tid: &str,
    report: &Value,
    fence: u64,
    dir: &Path,
    tag: &str,
) -> anyhow::Result<Worked> {
    write_files(&r.c, &r.k, report, dir)?;
    let text = prompt(&r.plan, &r.k.queue, tid, &dir.to_string_lossy());
    match &r.worker {
        Some(w) => run_worker(r, w, tid, fence, dir, &text, tag),
        None => hand_off(r, tid, report, fence, dir, &text, tag),
    }
}

/// Runs `w` on `text` for report `tid`, renewing its claim until the run
/// exits, then posts the outcome.json it wrote in `dir`.
fn run_worker(
    r: &Run,
    w: &Worker,
    tid: &str,
    fence: u64,
    dir: &Path,
    text: &str,
    tag: &str,
) -> anyhow::Result<Worked> {
    let who = w.name();
    let mut cmd = command(r, w, text, dir)?;
    {
        // Its own process group: a terminal's Ctrl-C reaches this process
        // alone, which stops it by its PID.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let (tx, heard) = mpsc::channel();
    let Some(key) = r.hands.listen(tx.clone()) else {
        return interrupted(r, tid, fence, tag, None);
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    eprintln!(
        "{tag}running {who} in {}; report files in {}",
        term::clean_line(&cwd.to_string_lossy()),
        term::clean_line(&dir.to_string_lossy())
    );
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            r.hands.unlisten(key);
            let _ = release(r, tid, fence);
            bail!("cannot run {}: {e}", w.program().to_string_lossy());
        }
    };
    let started = Instant::now();
    let steps = child.stdout.take().map(|out| show_steps(out, dir, tag));
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = tx.send(Heard::Exited(child.wait()));
    });
    let mut renewed = started;
    let status = loop {
        let to_renew = r.renew_every.saturating_sub(renewed.elapsed());
        let wait = r.limit.map_or(to_renew, |l| {
            to_renew.min(l.saturating_sub(started.elapsed()))
        });
        match heard.recv_timeout(wait) {
            Ok(Heard::Exited(s)) => break s.map_err(|e| e.to_string()),
            Ok(Heard::Interrupted) => {
                stop_group(pid, &heard);
                r.hands.unlisten(key);
                return interrupted(r, tid, fence, tag, Some(&who));
            }
            Err(RecvTimeoutError::Timeout) if r.limit.is_some_and(|l| started.elapsed() >= l) => {
                stop_group(pid, &heard);
                r.hands.unlisten(key);
                let why = over_limit(r.limit.unwrap_or_default());
                eprintln!("{tag}stopped {}: {why}", term::clean_line(&who));
                return post(r, tid, fence, Ended::Failed(why));
            }
            Err(RecvTimeoutError::Timeout) => {
                renewed = Instant::now();
                match renew(r, tid, fence) {
                    Ok(()) => eprintln!("{tag}still working, {}", took(started.elapsed())),
                    Err(e) if gone(&e) => {
                        stop_group(pid, &heard);
                        r.hands.unlisten(key);
                        return Ok(Worked::Lost(format!("{e:#}")));
                    }
                    Err(e) => {
                        eprintln!("{tag}clax queue consume: renewing the claim on {tid}: {e:#}")
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break Err("lost the run".into()),
        }
    };
    r.hands.unlisten(key);
    if let Some(steps) = steps {
        // A process the worker left behind may hold its output open.
        let _ = steps.recv_timeout(STOP_GRACE);
    }
    let file = std::fs::read_to_string(dir.join("outcome.json")).ok();
    let e = ended(&who, status, file, w.gated(r.allow_edits, &r.extra));
    post(r, tid, fence, e)
}

/// Why a report held for `limit` with no outcome was released: `no outcome
/// after 30 minutes` (seconds for a limit that is not whole minutes).
fn over_limit(limit: Duration) -> String {
    match limit.as_secs() {
        60 => "no outcome after 1 minute".into(),
        s if s % 60 == 0 && s > 0 => format!("no outcome after {} minutes", s / 60),
        s => format!("no outcome after {s} seconds"),
    }
}

/// How often a hand-off looks for its outcome.json.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// Hands report `tid` off to whatever works it outside this process:
/// writes `text` to `instructions.md` in `dir`, prints the hand-off line
/// on stdout, renews the claim until `outcome.json` appears in `dir`
/// ([`look`]), and posts it.
fn hand_off(
    r: &Run,
    tid: &str,
    report: &Value,
    fence: u64,
    dir: &Path,
    text: &str,
    tag: &str,
) -> anyhow::Result<Worked> {
    let instructions = dir.join("instructions.md");
    std::fs::write(&instructions, text)?;
    let (tx, heard) = mpsc::channel();
    let Some(key) = r.hands.listen(tx) else {
        return interrupted(r, tid, fence, tag, None);
    };
    let shown = term::clean_line(&dir.to_string_lossy());
    eprintln!("{tag}waiting for outcome.json in {shown}");
    let url = report_url(&r.c, &r.k, tid);
    if r.json {
        println!(
            "{}",
            json!({
                "event": "claimed",
                "report": tid,
                "url": url,
                "title": report["artifact"]["title"],
                "dir": dir.to_string_lossy(),
                "instructions": instructions.to_string_lossy(),
            })
        );
    } else {
        println!("claimed: {} in {shown}", term::clean_line(&url));
    }
    let started = Instant::now();
    let mut renewed = started;
    let mut before: Option<Vec<u8>> = None;
    let text = loop {
        if let Ok(Heard::Interrupted) = heard.recv_timeout(LOOK_EVERY) {
            r.hands.unlisten(key);
            return interrupted(r, tid, fence, tag, None);
        }
        let now = std::fs::read(dir.join("outcome.json")).ok();
        match look(now.as_deref(), before.as_deref()) {
            Look::Done(text) => break text,
            Look::Waiting => before = now,
        }
        if let Some(limit) = r.limit
            && started.elapsed() >= limit
        {
            r.hands.unlisten(key);
            return post(r, tid, fence, Ended::Failed(over_limit(limit)));
        }
        if renewed.elapsed() >= r.renew_every {
            renewed = Instant::now();
            match renew(r, tid, fence) {
                Ok(()) => eprintln!("{tag}still waiting, {}", took(started.elapsed())),
                Err(e) if gone(&e) => {
                    r.hands.unlisten(key);
                    return Ok(Worked::Lost(format!("{e:#}")));
                }
                Err(e) => eprintln!("{tag}clax queue consume: renewing the claim on {tid}: {e:#}"),
            }
        }
    };
    r.hands.unlisten(key);
    post(r, tid, fence, outcome_of(&text))
}

fn renew(r: &Run, tid: &str, fence: u64) -> anyhow::Result<()> {
    r.c.post(&r.k.report(tid, "/renew"), &json!({"fence": fence}))
        .map(drop)
}

/// Releases report `tid` under the lease of `fence`, to be offered again.
fn release(r: &Run, tid: &str, fence: u64) -> anyhow::Result<Value> {
    r.c.post(
        &r.k.report(tid, "/release"),
        &json!({"retry": true, "fence": fence}),
    )
}

/// After a stop reached the work on report `tid`, whose worker `who` (if
/// any) was stopped: releases the report and says so.
fn interrupted(
    r: &Run,
    tid: &str,
    fence: u64,
    tag: &str,
    who: Option<&str>,
) -> anyhow::Result<Worked> {
    let _ = release(r, tid, fence);
    match who {
        Some(w) => eprintln!(
            "{tag}clax queue consume: interrupted: stopped {} and released the claim",
            term::clean_line(w)
        ),
        None => eprintln!("{tag}clax queue consume: interrupted: released the claim"),
    }
    Err(Interrupted.into())
}

/// Posts `e` on report `tid` under the lease of `fence`. An outcome the
/// instance refuses (400) releases the report, saying why.
fn post(r: &Run, tid: &str, fence: u64, e: Ended) -> anyhow::Result<Worked> {
    for (tail, body) in calls(&e, fence) {
        match r.c.post(&r.k.report(tid, tail), &body) {
            Ok(_) => {}
            Err(err)
                if err
                    .downcast_ref::<Refused>()
                    .is_some_and(|r| r.status == 400) =>
            {
                let why = format!("the instance refused the outcome: {err:#}");
                for (tail, body) in calls(&Ended::Failed(why.clone()), fence) {
                    r.c.post(&r.k.report(tid, tail), &body)?;
                }
                return Ok(Worked::Posted(Ended::Failed(why)));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(Worked::Posted(e))
}

/// How long a worker's process group has to end after SIGTERM before
/// SIGKILL.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// Stops the process group the worker (process `pid`) leads: SIGTERM, then
/// SIGKILL after [`STOP_GRACE`] or at another stop; returns once the
/// worker has exited.
fn stop_group(pid: u32, heard: &mpsc::Receiver<Heard>) {
    use nix::sys::signal::{Signal, killpg};
    let group = nix::unistd::Pid::from_raw(pid as i32);
    let _ = killpg(group, Signal::SIGTERM);
    loop {
        match heard.recv_timeout(STOP_GRACE) {
            Ok(Heard::Exited(_)) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Heard::Interrupted) | Err(RecvTimeoutError::Timeout) => {
                let _ = killpg(group, Signal::SIGKILL);
            }
        }
    }
    let _ = killpg(group, Signal::SIGKILL);
}

fn read_file(p: &Path) -> anyhow::Result<String> {
    std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))
}

pub fn run(cli: &crate::Cli, home: &Home, a: &ConsumeArgs) -> anyhow::Result<()> {
    let plan = Plan {
        procedure: a.prompt.as_deref().map(read_file).transpose()?,
        instructions: a.instructions.as_deref().map(read_file).transpose()?,
        pr: a.pr,
    };
    if a.print_prompt {
        print!(
            "{}",
            prompt(&plan, "<queue ID>", "<report ID>", "<report directory>")
        );
        return Ok(());
    }
    if let Some(r) = &a.report {
        check_id(r, "report")?;
    }
    if let Some(s) = &a.session {
        check_id(s, "session")?;
    }
    let worker = match (&a.exec, a.agent) {
        (Some(p), _) => Some(Worker::Exec(p.clone())),
        (None, Some(agent)) => Some(Worker::Agent(agent)),
        (None, None) => None,
    };
    match &worker {
        None if a.allow_edits => bail!(
            "--allow-edits is for a harness named with --agent: without --agent or --exec, no worker runs"
        ),
        None if !a.worker_args.is_empty() => bail!(
            "arguments after `--` are for --agent's harness or --exec's program: without either, no worker runs"
        ),
        Some(w) if !runnable(w.program()) => {
            let bin = w.program().to_string_lossy();
            match w {
                Worker::Agent(agent) => bail!(
                    "cannot find {bin}: install {}, or name another harness with --agent",
                    agent.display()
                ),
                Worker::Exec(_) => bail!("cannot find {bin}: --exec names a program to run"),
            }
        }
        _ => {}
    }
    let (c, k) = open(cli, home, a)?;
    let hands = Arc::new(Hands::default());
    listen(hands.clone(), a.stop_on_eof);
    let n = a.parallel;
    if let Some(w) = &worker
        && w.gated(a.allow_edits, &a.worker_args)
    {
        eprintln!(
            "warning: without --allow-edits, {} can read each report but may not be allowed to change files or write its outcome",
            w.name()
        );
    }
    let with = worker
        .as_ref()
        .map(|w| format!(" with {}", term::clean_line(&w.name())))
        .unwrap_or_default();
    let at_once = if n > 1 {
        format!(", {n} at a time")
    } else {
        String::new()
    };
    let waiting = if a.report.is_some() {
        ""
    } else {
        ": waiting for reports"
    };
    eprintln!(
        "consuming queue {} as {}{with}{at_once}{waiting}",
        k.queue,
        k.shown()
    );
    if cli.json && worker.is_none() {
        println!(
            "{}",
            json!({
                "event": "consuming",
                "queue": k.queue,
                "consumer": {"id": k.id, "name": k.name},
                "parallel": n,
            })
        );
    }
    let r = Arc::new(Run {
        c,
        k,
        worker,
        plan,
        extra: a.worker_args.clone(),
        allow_edits: a.allow_edits,
        renew_every: Duration::from_secs(a.renew_secs.max(1)),
        limit: match (a.limit, a.limit_secs) {
            (Some(m), _) => Some(Duration::from_secs(m.saturating_mul(60))),
            (None, s) => s.map(Duration::from_secs),
        },
        session: a.session.clone(),
        report: a.report.clone(),
        once: a.once,
        parallel: n > 1,
        json: cli.json,
        hands,
    });
    let (finished, results) = mpsc::channel();
    for _ in 0..n {
        let r = Arc::clone(&r);
        let finished = finished.clone();
        std::thread::spawn(move || {
            let _ = finished.send(consume(&r));
        });
    }
    drop(finished);
    let mut done = 0;
    for result in results {
        match result {
            Ok(()) => done += 1,
            Err(err) => {
                // Every other report's work is stopped and its claim
                // released before the process ends.
                r.hands.stop();
                r.hands.wait_idle();
                if err.is::<Interrupted>() {
                    std::process::exit(130);
                }
                return Err(err);
            }
        }
    }
    if done < n {
        bail!("a thread working reports ended without a result");
    }
    Ok(())
}

/// Works reports on one thread, printing each one's outcome line, until
/// `--report` or `--once` has had its report.
///
/// # Errors
/// [`work`]'s and [`next`]'s; [`Interrupted`] once the run stops.
fn consume(r: &Run) -> anyhow::Result<()> {
    loop {
        if r.hands.stopping() {
            return Err(Interrupted.into());
        }
        let tid = match &r.report {
            Some(t) => t.clone(),
            None => match next(&r.c, &r.k)? {
                Some(t) => t,
                None => continue,
            },
        };
        if !r.hands.take() {
            return Err(Interrupted.into());
        }
        let worked = work(r, &tid);
        if let Ok(Some(w)) = &worked {
            print_outcome(r, &tid, w);
        }
        let held = r.hands.put();
        if worked?.is_none() {
            continue;
        }
        if r.report.is_some() || r.once {
            return Ok(());
        }
        if held == 0 && !r.hands.stopping() {
            eprintln!("waiting for reports");
        }
    }
}

/// Prints report `tid`'s outcome line on stdout: its outcome and its
/// link, or one JSON object with `--json`.
fn print_outcome(r: &Run, tid: &str, w: &Worked) {
    let url = report_url(&r.c, &r.k, tid);
    let e = match w {
        Worked::Posted(e) => e,
        Worked::Lost(why) => {
            if r.json {
                println!(
                    "{}",
                    json!({"report": tid, "url": url, "outcome": "lost", "failed": why})
                );
            } else {
                println!("lost the claim: {}", term::clean_line(&url));
                eprintln!(
                    "{}clax queue consume: {}",
                    tag(tid, r.parallel),
                    term::clean_line(why)
                );
            }
            return;
        }
    };
    if r.json {
        let mut line = json!({"report": tid, "url": url});
        match e {
            Ended::Outcome(o) => {
                line["outcome"] = json!(match o {
                    Outcome::Fix { .. } => "fix",
                    Outcome::Reply { .. } => "reply",
                    Outcome::Release { .. } => "release",
                });
            }
            Ended::Failed(why) => {
                line["outcome"] = json!("release");
                line["failed"] = json!(why);
            }
        }
        println!("{line}");
    } else {
        println!("{}: {}", label(e), term::clean_line(&url));
    }
}

/// The next report offered, after one wait on the instance (`None`: none
/// came). A refusal ends the run; anything else is retried after a pause.
fn next(c: &Client, k: &Consumer) -> anyhow::Result<Option<String>> {
    let path = k.at(&format!("/next?wait={WAIT_SECS}"));
    match call(
        c,
        reqwest::Method::GET,
        &path,
        None,
        Some(Duration::from_secs(WAIT_SECS + 20)),
    ) {
        Ok(v) => Ok(v["report"]["id"].as_str().map(str::to_string)),
        Err(e) if e.downcast_ref::<Refused>().is_some_and(|r| r.status < 500) => Err(e),
        Err(e) => {
            eprintln!("clax queue consume: {e:#}; trying again");
            std::thread::sleep(Duration::from_secs(5));
            Ok(None)
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    fn ok() -> Result<ExitStatus, String> {
        Ok(ExitStatus::from_raw(0))
    }

    #[test]
    fn the_prompt_for_a_sample_report_is_its_golden() {
        let plan = Plan {
            procedure: None,
            instructions: None,
            pr: false,
        };
        let got = prompt(
            &plan,
            "01JBQQ00000000000000000001",
            "01JB9T00000000000000000001",
            "/tmp/clax-report-01JB9T00000000000000000001",
        );
        let golden = include_str!("consume.prompt.golden");
        if std::env::var_os("CLAX_UPDATE_GOLDEN").is_some() {
            std::fs::write(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/commands/queue/consume.prompt.golden"),
                &got,
            )
            .unwrap();
            return;
        }
        assert_eq!(got, golden, "CLAX_UPDATE_GOLDEN=1 rewrites the golden");
    }

    #[test]
    fn a_procedure_replaces_the_default_and_the_rest_is_appended() {
        let plan = Plan {
            procedure: Some("Only triage it.\n".into()),
            instructions: Some("Use pnpm.\n".into()),
            pr: true,
        };
        let p = prompt(&plan, "q", "t", "/d");
        assert!(p.contains("`/d/outcome.json`"), "{p}");
        assert!(!p.contains(PROCEDURE), "{p}");
        let tail = &p[p.find("Only triage it.").unwrap()..];
        assert_eq!(tail, format!("Only triage it.\n\n{PR}\n\nUse pnpm.\n"));
    }

    #[test]
    fn an_outcome_is_posted_and_anything_else_releases_saying_why() {
        let fix = ended(
            "claude",
            ok(),
            Some(
                r#"{"outcome":"fix","summary":"Rounds the total","url":"https://x/pull/1"}"#.into(),
            ),
            false,
        );
        assert_eq!(
            calls(&fix, 3),
            [(
                "/fix",
                json!({"summary": "Rounds the total", "url": "https://x/pull/1", "fence": 3})
            )]
        );
        let reply = ended(
            "claude",
            ok(),
            Some(r#"{"outcome":"reply","body":"Which order?"}"#.into()),
            false,
        );
        assert_eq!(
            calls(&reply, 3),
            [
                ("/comments", json!({"body": "Which order?", "fence": 3})),
                ("/release", json!({"fence": 3}))
            ]
        );
        let release = ended(
            "claude",
            ok(),
            Some(r#"{"outcome":"release","note":"No repro"}"#.into()),
            false,
        );
        assert_eq!(
            calls(&release, 3),
            [("/release", json!({"note": "No repro", "fence": 3}))]
        );

        for (status, file, why) in [
            (ok(), None, "codex wrote no outcome.json"),
            (
                ok(),
                Some("{}".to_string()),
                "outcome.json is not an outcome",
            ),
            (
                ok(),
                Some(r#"{"outcome":"fix","summary":" "}"#.to_string()),
                "outcome.json's fix has no summary",
            ),
            (
                Ok(ExitStatus::from_raw(256)),
                Some(r#"{"outcome":"release"}"#.to_string()),
                "codex exit status: 1",
            ),
            (Err("not found".to_string()), None, "codex did not run"),
        ] {
            let e = ended("codex", status, file, false);
            let Ended::Failed(got) = &e else {
                panic!("{e:?}");
            };
            assert!(got.starts_with(why), "{got}");
            let posted = calls(&e, 3);
            assert_eq!(posted.len(), 1);
            assert_eq!(posted[0].0, "/release");
            assert!(posted[0].1["note"].as_str().unwrap().contains(why));
        }
    }

    #[test]
    fn a_claim_or_lease_refused_for_good_is_gone_and_a_transport_error_is_not() {
        let refused = |status| {
            anyhow::Error::from(Refused {
                status,
                code: "x".into(),
                message: "y".into(),
            })
        };
        for status in [401, 404, 409] {
            assert!(gone(&refused(status)), "{status}");
        }
        for (status, code) in [
            (404, "not_found"),
            (409, "thread_taken"),
            (409, "not_claimable"),
        ] {
            let e = anyhow::Error::from(Refused {
                status,
                code: code.into(),
                message: "refused".into(),
            });
            assert!(gone(&e), "a claim refused {code} is passed over");
        }
        assert!(!gone(&refused(503)));
        assert!(!gone(&anyhow!("connection reset")));
    }

    #[test]
    fn a_program_is_runnable_by_path_or_on_path() {
        assert!(runnable(std::ffi::OsStr::new("/bin/sh")));
        assert!(!runnable(std::ffi::OsStr::new("/nowhere/claude")));
        assert!(!runnable(std::ffi::OsStr::new(
            "no-such-program-for-clax-tests"
        )));
    }

    fn line(w: &Worker, extra: &[&str], allow_edits: bool) -> String {
        let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
        let args = w.args("PROMPT", Path::new("/r"), &extra, allow_edits);
        let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        format!("{} {}", w.program().to_string_lossy(), args.join(" "))
    }

    #[test]
    fn each_worker_runs_once_on_the_prompt_with_the_report_directory() {
        let stream = "--output-format stream-json --verbose";
        let claude_edits = "--permission-mode acceptEdits --allowedTools Bash,Read,Edit,Write";
        for (agent, plain, edits) in [
            (
                Agent::Claude,
                format!("claude --add-dir /r {stream} -p PROMPT -x y"),
                format!("claude --add-dir /r {claude_edits} {stream} -p PROMPT -x y"),
            ),
            (
                Agent::Codex,
                "codex exec --add-dir /r -x y PROMPT".into(),
                "codex exec --add-dir /r --sandbox danger-full-access -x y PROMPT".into(),
            ),
            (
                Agent::Pi,
                "pi -p -x y PROMPT".into(),
                "pi -p -x y PROMPT".into(),
            ),
            (
                Agent::Grok,
                "grok --add-dir /r -p PROMPT -x y".into(),
                "grok --add-dir /r --always-approve -p PROMPT -x y".into(),
            ),
            (
                Agent::Antigravity,
                "agy --add-dir /r -p PROMPT -x y".into(),
                "agy --add-dir /r --dangerously-skip-permissions -p PROMPT -x y".into(),
            ),
        ] {
            let w = Worker::Agent(agent);
            assert_eq!(line(&w, &["-x", "y"], false), plain);
            assert_eq!(line(&w, &["-x", "y"], true), edits);
            assert_eq!(w.gated(false, &[]), agent != Agent::Pi, "{agent:?}");
            assert!(!w.gated(true, &[]), "{agent:?}");
        }
        let work = Worker::Exec("./work".into());
        assert_eq!(line(&work, &["-x", "y"], true), "./work -x y PROMPT");
        assert!(!work.gated(false, &[]));
        assert_eq!(Worker::Exec("/opt/bin/work".into()).name(), "work");
        assert_eq!(Worker::Agent(Agent::Antigravity).name(), "agy");
    }

    #[test]
    fn a_permission_or_output_option_of_the_users_own_is_left_alone() {
        let claude = Worker::Agent(Agent::Claude);
        let own = ["--permission-mode=bypassPermissions"];
        assert_eq!(
            line(&claude, &own, true),
            "claude --add-dir /r --output-format stream-json --verbose -p PROMPT --permission-mode=bypassPermissions"
        );
        assert!(!claude.gated(false, &own.map(String::from)));
        assert_eq!(
            line(&claude, &["--output-format", "text"], false),
            "claude --add-dir /r -p PROMPT --output-format text"
        );
        assert!(!claude.streams(&["--output-format".into(), "json".into()]));
        let codex = Worker::Agent(Agent::Codex);
        assert_eq!(
            line(&codex, &["-s", "workspace-write"], true),
            "codex exec --add-dir /r -s workspace-write PROMPT"
        );
        assert!(!has_option(&["--modelx".into()], &["--mode"]));
    }

    #[test]
    fn claudes_stream_shows_one_line_per_step() {
        let bases = [
            Path::new("/tmp/clax-report-01JB9T00000000000000000001"),
            Path::new("/work/app"),
        ];
        let shown: Vec<String> = include_str!("consume.claude-stream.jsonl")
            .lines()
            .filter_map(|l| claude_step(l, &bases))
            .collect();
        assert_eq!(
            shown,
            [
                "reading a.txt",
                "running: git worktree add ../wt -b fix-a && printf 'b\\n' > ../wt/b.txt && git -C ../wt add b.txt && git -C ../wt commit…",
                "writing /work/wt/c.txt",
                "writing outcome.json",
                "stopped: Reached maximum number of turns (2)",
                "Both calls are done: - `a.txt` contains one line: `hello world`. - `outcome.json` was created in the report directory w…",
            ]
        );
    }

    #[test]
    fn a_step_is_one_safe_line_and_unknown_events_show_nothing() {
        let step = |l: &str| claude_step(l, &[Path::new("/w")]);
        assert_eq!(step(r#"{"type":"stream_event","event":{}}"#), None);
        assert_eq!(
            step(
                r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"x"}]}}"#
            ),
            None
        );
        assert_eq!(
            step(r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#),
            None
        );
        assert_eq!(step(r#"{"type":"assistant"}"#), None);
        assert_eq!(step("  "), None);
        assert_eq!(
            step("Error: not signed in").as_deref(),
            Some("Error: not signed in")
        );
        for (block, shown) in [
            (
                r#"{"type":"tool_use","name":"Edit","input":{"file_path":"/w/src/x.rs"}}"#,
                "editing src/x.rs",
            ),
            (
                r#"{"type":"tool_use","name":"Grep","input":{"pattern":"total"}}"#,
                "searching for total",
            ),
            (
                r#"{"type":"tool_use","name":"TodoWrite","input":{}}"#,
                "using TodoWrite",
            ),
            (
                r#"{"type":"tool_use","name":"Bash","input":{"command":"cargo test\necho \u001b[31mdone"}}"#,
                "running: cargo test echo \\x1b[31mdone",
            ),
            (
                r#"{"type":"text","text":"  Found it.\n\nThe total skips tax.  "}"#,
                "Found it. The total skips tax.",
            ),
        ] {
            let l = format!(r#"{{"type":"assistant","message":{{"content":[{block}]}}}}"#);
            assert_eq!(step(&l).as_deref(), Some(shown), "{block}");
        }
        let refused = r#"{"type":"result","subtype":"success","is_error":false,"permission_denials":[{"tool_name":"Write"},{"tool_name":"Bash"},{"tool_name":"Write"}]}"#;
        assert_eq!(step(refused).as_deref(), Some("not allowed: Write, Bash"));
    }

    #[test]
    fn a_run_without_leave_to_edit_that_wrote_nothing_says_so() {
        let Ended::Failed(why) = ended("claude", ok(), None, true) else {
            panic!()
        };
        assert!(why.contains("--allow-edits"), "{why}");
        assert!(matches!(
            ended(
                "claude",
                ok(),
                Some(r#"{"outcome":"release"}"#.into()),
                true
            ),
            Ended::Outcome(_)
        ));
    }

    #[test]
    fn an_outcome_file_is_done_once_it_is_json_or_stops_changing() {
        let fix = br#"{"outcome":"fix","summary":"S"}"#;
        assert_eq!(look(None, None), Look::Waiting);
        assert_eq!(look(None, Some(b"{")), Look::Waiting, "removed again");
        assert_eq!(
            look(Some(fix), None),
            Look::Done(String::from_utf8_lossy(fix).into_owned())
        );
        // Being written: not JSON yet, and changed since the look before.
        assert_eq!(look(Some(b""), None), Look::Waiting);
        assert_eq!(look(Some(br#"{"outcome":"#), Some(b"")), Look::Waiting);
        // Unchanged and still not JSON: final, and not an outcome.
        let Look::Done(text) = look(Some(b"{\"outcome\":"), Some(b"{\"outcome\":")) else {
            panic!("unchanged bytes are final");
        };
        assert!(
            matches!(outcome_of(&text), Ended::Failed(why) if why.starts_with("outcome.json is not an outcome")),
            "{text}"
        );
        // JSON that is not an outcome is final at once.
        assert_eq!(look(Some(b"{}"), None), Look::Done("{}".into()));
    }

    #[test]
    fn a_report_is_tagged_only_when_several_are_worked_at_once() {
        let tid = "01JB9T00000000000000ABC123";
        assert_eq!(tag(tid, false), "");
        assert_eq!(tag(tid, true), "[ABC123] ");
        assert_eq!(tag("t1", true), "[t1] ");
    }

    #[test]
    fn stopping_tells_every_wait_and_takes_nothing_more() {
        let h = Hands::default();
        assert!(h.take());
        assert!(h.take());
        let (a, heard_a) = mpsc::channel();
        let (b, heard_b) = mpsc::channel();
        let ka = h.listen(a).unwrap();
        h.listen(b).unwrap();
        h.unlisten(ka);

        assert!(!h.stop(), "two reports are held");
        assert!(matches!(heard_b.try_recv(), Ok(Heard::Interrupted)));
        assert!(heard_a.try_recv().is_err(), "a wait gone hears nothing");
        assert!(!h.stop());
        assert!(heard_b.try_recv().is_err(), "a stop is told once");
        assert!(!h.interrupt());
        assert!(
            matches!(heard_b.try_recv(), Ok(Heard::Interrupted)),
            "each Ctrl-C is told"
        );

        assert!(!h.take(), "nothing more is taken");
        let (c, _heard_c) = mpsc::channel();
        assert!(h.listen(c).is_none(), "nothing more listens");
        assert_eq!(h.put(), 1);
        assert_eq!(h.put(), 0);
        h.wait_idle();
        assert!(h.interrupt(), "nothing is held");
    }

    #[test]
    fn a_limit_reached_says_how_long_in_minutes() {
        for (secs, why) in [
            (60, "no outcome after 1 minute"),
            (1800, "no outcome after 30 minutes"),
            (0, "no outcome after 0 seconds"),
            (90, "no outcome after 90 seconds"),
        ] {
            assert_eq!(over_limit(Duration::from_secs(secs)), why);
        }
    }

    #[test]
    fn a_duration_is_shown_short() {
        for (secs, shown) in [(5, "5s"), (125, "2m"), (3900, "1h05m")] {
            assert_eq!(took(Duration::from_secs(secs)), shown);
        }
    }

    #[test]
    fn blank_links_are_left_out_of_a_fix() {
        let fix = ended(
            "claude",
            ok(),
            Some(r#"{"outcome":"fix","summary":"S","url":"","verify_url":"  "}"#.into()),
            false,
        );
        assert_eq!(
            calls(&fix, 1),
            [("/fix", json!({"summary": "S", "fence": 1}))]
        );
    }

    #[test]
    fn a_token_names_its_queue_and_consumer() {
        let q = "01JBQQ00000000000000000001";
        let k = "01JBQK00000000000000000001";
        assert_eq!(
            token_ids(&format!("cxk_{q}.{k}.s3cret")),
            Some((q.to_string(), k.to_string()))
        );
        assert_eq!(token_ids(&format!("cxq_{q}.{k}.s")), None);
        assert_eq!(token_ids("cxk_nope"), None);
    }
}
