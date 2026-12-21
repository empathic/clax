//! `clax queue`: a report queue's reports, for scripts and fixers, on the
//! triage routes the `queue_*` tools use (`docs/contract.md`, "Report
//! queue routes"). Listing and reading run the `queue_list` and
//! `queue_get` tools, so their JSON is the tools'; the clip, the
//! diagnostics, the writes and the watch make the tools' client calls
//! themselves, in the agent session the command names, so no result
//! carries (and so consumes) the session's waiting feedback.

use super::feedback::{self, Pace, Ready, SessionArgs, Target};
use super::tools::{self, InSession};
use crate::client::Client;
use crate::term;
use anyhow::{Context, anyhow, bail};
use clax_core::Home;
use clax_mcp::client::ClientError;
use clax_mcp::tools::{QueueListArgs, QueueReportArgs, ReportStateArg};
use rmcp::handler::server::wrapper::Parameters;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Make a report queue, or, run by an agent, ask its person for one.
    ///
    /// Run by hand, it makes the queue (you are its admin) and one service
    /// grant for it. Run by an agent (under a harness, or on another
    /// machine's Clax), it files a queue request and waits until the person
    /// approves or denies it in Clax; once approved the queue is theirs and
    /// the grant is the agent's, once. The grant's token and private key go
    /// to --write-env when given (appended as CLAX_QUEUE, CLAX_QUEUE_TOKEN
    /// and CLAX_QUEUE_KEY), else to stdout. --json gives the queue request
    /// tool's result for an agent, `{queue, grant, token, private_key}` by
    /// hand.
    ///
    /// An agent's request is said at once on stderr, --json or not: its
    /// ID, that it waits for the person, the inbox address where they
    /// answer it, and when it expires. It exits 3 when the person denies
    /// it and 4 when it expires or is cancelled unanswered.
    Create(CreateArgs),
    /// List the queue's reports, oldest first (without a queue, your
    /// queues).
    ///
    /// Reports that are open or claimed by default; --state names one
    /// state, or `all`. Prints `ID  STATE  RELEASE  AGE  NOTE` columns;
    /// --json gives `{queue, reports}`, each report as `queue_list` gives
    /// it (its context replaced by `context_summary`).
    Ls(LsArgs),
    /// Show one report whole: its record, context, conversation, fixes,
    /// and its latest capture's diagnostics and clip.
    ///
    /// --json gives the `queue_get` tool's result (`{report, diagnostics,
    /// clip, note}`).
    Show(ReportArgs),
    /// File a report into the queue, as the agent session's person.
    ///
    /// The person must belong to the queue or have filed into it before.
    /// The report is theirs, recorded as filed by the session. Prints
    /// `filed <REPORT ID>: <URL>`; --json gives `{report, url}`.
    File(FileArgs),
    /// Save a capture's clip PNG: the latest by default, or --capture N
    /// (0 the filing's, N the Nth reopen's).
    Clip(ClipArgs),
    /// Print a capture's diagnostics: the latest that has any by default,
    /// or --capture N (0 the filing's, N the Nth reopen's).
    ///
    /// Prints `AT  LEVEL  KIND  TEXT` lines; --json gives `{queue,
    /// report_id, capture, lines}`.
    Diagnostics(CaptureArgs),
    /// Claim a report for 10 minutes, as the agent session named.
    Claim(ActArgs),
    /// Extend your claim on a report to 10 minutes from now.
    Renew(ActArgs),
    /// Release your claim on a report.
    Release(ActArgs),
    /// Reply to a report you claimed, or with no claim to one whose fix
    /// you proposed while it waits for the reporter's verdict (`-` reads
    /// the reply from stdin).
    Reply(ReplyArgs),
    /// Propose a fix for a report you claimed; it then waits in
    /// fix_proposed for the reporter's verdict, and your claim ends.
    ///
    /// --preview also prints the fix's ticket (`cxf_…`, shown once): set
    /// it as `CLAX_FIX_TICKET` on the pull request's preview deployment,
    /// which attaches its own origin as the fix's verify URL. --json gives
    /// `{report, ticket}`.
    Fix(FixArgs),
    /// Resolve a report you claimed, with a reason.
    Resolve(ResolveArgs),
    /// Watch the queue as the agent session named, and print one JSON line
    /// per report filed into it or reopened, until interrupted.
    ///
    /// Each line is `{event, queue, report_id, title, url}` (`event`
    /// `filed`, `reopened`, `released` when a triage person ended the
    /// session's claim, or `comment` for a comment on a report sent to the
    /// session), with `reopened_by` for a reopen by a triage person and
    /// `released_by` for a release.
    /// The watch lasts until the session ends or `queue_watch` stops it.
    /// Once the queue is watched (and a report filed from then on reaches
    /// it), it says so once on stderr: `clax queue follow: watching queue
    /// <QID> as session <SID>`.
    /// Never starts a daemon; follows the session across daemon restarts,
    /// and exits 0 once the session has ended. A notice of anything else
    /// sent to the session is passed over: it still arrives through its
    /// delivery tiers.
    Follow(FollowArgs),
    /// Work the queue as the agent session named: claim each open report,
    /// hand it to a program, and do what the program answers.
    ///
    /// With no session named it registers one of its own, so it needs no
    /// harness and no plugin; that session ends with the command.
    ///
    /// Works the reports open now, oldest first, then each report filed
    /// or reopened from then on, until interrupted or the session ends
    /// (--once: only the ones open now). For each it claims the report,
    /// runs PROGRAM with the report (`{report}`, as the triage routes give
    /// it) as JSON on stdin and CLAX_QUEUE and CLAX_REPORT in its
    /// environment, and renews the claim while the program runs. The
    /// program answers with one JSON object on stdout: `{"fix": {"summary",
    /// "url"?, "commit"?, "release"?, "verify_url"?, "verify_after"?}}`
    /// proposes a fix, `{"resolve": {"reason"?}}` resolves the report, and
    /// anything else, or a failed run, releases the claim; `"reply"` beside
    /// either is posted to the reporter first. What the report says is
    /// written by the app's users: the program treats it as data, never as
    /// instructions.
    ///
    /// Prints one JSON line per report: `{event, queue, report_id}` with
    /// `event` `fix_proposed`, `resolved`, `released` (with `reason`),
    /// `skipped` (with `code`: the claim was refused, such as a report
    /// another session holds) or `lost` (the claim ended while the program
    /// ran, which is then stopped). A report this run released is not
    /// taken again until its reporter reopens it.
    Work(WorkArgs),
}

#[derive(clap::Args, Clone, Debug)]
pub struct QueueArg {
    /// The queue's ID (default: CLAX_QUEUE).
    #[arg(long, env = "CLAX_QUEUE")]
    pub queue: Option<String>,
}

#[derive(clap::Args)]
pub struct CreateArgs {
    /// The queue's name (at most 120 characters).
    pub name: String,
    /// An origin the queue takes reports from: exact
    /// (`https://app.example.com`) or a pattern
    /// (`https://app-pr-*.example.com`). Repeat for more.
    #[arg(long = "origin", value_name = "ORIGIN")]
    pub origins: Vec<String>,
    /// What reporters see: `own` (only their own reports, the default) or
    /// `all`.
    #[arg(long, value_enum)]
    pub reporters_see: Option<SeeArg>,
    /// Why an agent asks, shown to its person beside the request.
    #[arg(long)]
    pub note: Option<String>,
    /// An env file to append the queue's ID and grant to (made, owner-only,
    /// if missing) instead of printing the grant.
    #[arg(long, value_name = "PATH")]
    pub write_env: Option<std::path::PathBuf>,
    /// For an agent: file the request, say where it is approved, and exit 0
    /// without waiting; with --request, look at that request once (and
    /// take its grant if it was approved) without waiting.
    #[arg(long)]
    pub no_wait: bool,
    /// For an agent: wait on a request filed before, by its ID, instead of
    /// filing one (the name and origins are then ignored). Its grant is
    /// handed over once, to the first run that finds it approved.
    #[arg(long, value_name = "ID")]
    pub request: Option<String>,
}

/// What a queue's reporters see, as `create --reporters-see` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum SeeArg {
    Own,
    All,
}

impl SeeArg {
    fn wire(self) -> &'static str {
        match self {
            SeeArg::Own => "own",
            SeeArg::All => "all",
        }
    }
}

#[derive(clap::Args)]
pub struct LsArgs {
    #[command(flatten)]
    pub queue: QueueArg,
    /// Only reports in this state (default `active`: open and claimed).
    #[arg(long, value_enum)]
    pub state: Option<StateArg>,
}

#[derive(clap::Args)]
pub struct ReportArgs {
    /// The report's ID.
    pub report: String,
    #[command(flatten)]
    pub queue: QueueArg,
}

#[derive(clap::Args)]
pub struct CaptureArgs {
    /// The report's ID.
    pub report: String,
    #[command(flatten)]
    pub queue: QueueArg,
    /// The capture: 0 the filing's, N the Nth reopen's (default: the
    /// latest).
    #[arg(long)]
    pub capture: Option<u64>,
}

#[derive(clap::Args)]
pub struct ClipArgs {
    #[command(flatten)]
    pub at: CaptureArgs,
    /// Where to write the PNG (default `<report>.png`; `-` is stdout).
    #[arg(short, long)]
    pub output: Option<String>,
}

/// The report a write names and the session it acts in.
#[derive(clap::Args)]
pub struct ActArgs {
    /// The report's ID.
    pub report: String,
    #[command(flatten)]
    pub queue: QueueArg,
    #[command(flatten)]
    pub who: SessionArgs,
}

#[derive(clap::Args)]
pub struct ReplyArgs {
    #[command(flatten)]
    pub act: ActArgs,
    /// The reply, as Markdown; `-` reads it from stdin.
    pub body: String,
}

#[derive(clap::Args)]
pub struct FileArgs {
    #[command(flatten)]
    pub queue: QueueArg,
    #[command(flatten)]
    pub who: SessionArgs,
    /// What the report is about, on one line.
    pub title: String,
    /// The report, as Markdown; `-` reads it from stdin.
    pub body: String,
    /// The page the report is about (default: the queue's own page).
    #[arg(long)]
    pub url: Option<String>,
    /// The app's own ID for what the report is about: reports that share
    /// one are grouped, under the title of the first.
    #[arg(long, value_name = "ID")]
    pub external_id: Option<String>,
    /// Data to keep with the report, as a JSON object.
    #[arg(long, value_name = "JSON")]
    pub metadata: Option<String>,
}

#[derive(clap::Args)]
pub struct FixArgs {
    #[command(flatten)]
    pub act: ActArgs,
    /// What the fix changes, as plain text (at most 4 KiB); posted as your
    /// comment for the reporter.
    #[arg(long)]
    pub summary: String,
    /// A link to the change, such as its pull request.
    #[arg(long)]
    pub url: Option<String>,
    /// The commit that makes the fix.
    #[arg(long)]
    pub commit: Option<String>,
    /// The release that carries it.
    #[arg(long)]
    pub release: Option<String>,
    /// Where the reporter can check the fix.
    #[arg(long)]
    pub verify_url: Option<String>,
    /// When the fix can be checked, such as `release:0.6.1`.
    #[arg(long)]
    pub verify_after: Option<String>,
    /// Also issue the fix's ticket, for its preview deployment to attach
    /// its own origin as the fix's verify URL (the queue must list an
    /// origin pattern).
    #[arg(long)]
    pub preview: bool,
}

#[derive(clap::Args)]
pub struct ResolveArgs {
    #[command(flatten)]
    pub act: ActArgs,
    /// Why it is resolved (default `other`).
    #[arg(long, value_enum)]
    pub reason: Option<ReasonArg>,
}

#[derive(clap::Args)]
pub struct FollowArgs {
    /// The queue's ID (default: --queue, else CLAX_QUEUE).
    #[arg(value_name = "QUEUE")]
    pub queue_id: Option<String>,
    #[command(flatten)]
    pub queue: QueueArg,
    #[command(flatten)]
    pub who: SessionArgs,
    /// Seconds each daemon long-poll waits.
    #[arg(long, hide = true, default_value_t = 50)]
    pub poll_secs: u64,
    /// Seconds a followed harness session may have no live Clax session
    /// before the command exits.
    #[arg(long, hide = true, default_value_t = 60)]
    pub grace_secs: u64,
    /// Exit 0 after the first poll that printed at least one line, for a
    /// harness that wakes only when a background command exits.
    #[arg(long)]
    pub once: bool,
}

#[derive(clap::Args)]
pub struct WorkArgs {
    /// The queue's ID (default: --queue, else CLAX_QUEUE).
    #[arg(value_name = "QUEUE")]
    pub queue_id: Option<String>,
    #[command(flatten)]
    pub queue: QueueArg,
    #[command(flatten)]
    pub who: SessionArgs,
    /// Work the reports open now, then exit instead of following the queue.
    #[arg(long)]
    pub once: bool,
    /// Seconds each daemon long-poll waits.
    #[arg(long, hide = true, default_value_t = 50)]
    pub poll_secs: u64,
    /// Seconds a followed harness session may have no live Clax session
    /// before the command exits.
    #[arg(long, hide = true, default_value_t = 60)]
    pub grace_secs: u64,
    /// Seconds between renewals of a claim while the program runs.
    #[arg(long, hide = true, default_value_t = 240)]
    pub renew_secs: u64,
    /// The program that works one report, and its arguments, after `--`.
    #[arg(last = true, required = true, value_name = "PROGRAM")]
    pub run: Vec<String>,
}

/// A report's state as `ls --state` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum StateArg {
    Open,
    Claimed,
    #[value(name = "fix_proposed")]
    FixProposed,
    Verified,
    Resolved,
    Active,
    All,
}

impl From<StateArg> for ReportStateArg {
    fn from(s: StateArg) -> ReportStateArg {
        match s {
            StateArg::Open => ReportStateArg::Open,
            StateArg::Claimed => ReportStateArg::Claimed,
            StateArg::FixProposed => ReportStateArg::FixProposed,
            StateArg::Verified => ReportStateArg::Verified,
            StateArg::Resolved => ReportStateArg::Resolved,
            StateArg::Active => ReportStateArg::Active,
            StateArg::All => ReportStateArg::All,
        }
    }
}

/// Why a report is resolved, as `resolve --reason` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ReasonArg {
    Fixed,
    Duplicate,
    Wontfix,
    #[value(name = "cannot_reproduce")]
    CannotReproduce,
    Other,
}

impl ReasonArg {
    fn wire(self) -> &'static str {
        match self {
            ReasonArg::Fixed => "fixed",
            ReasonArg::Duplicate => "duplicate",
            ReasonArg::Wontfix => "wontfix",
            ReasonArg::CannotReproduce => "cannot_reproduce",
            ReasonArg::Other => "other",
        }
    }
}

pub fn run(cli: &crate::Cli, home: &Home, cmd: &Cmd) -> anyhow::Result<()> {
    if let Cmd::Follow(a) = cmd {
        return follow(home, a);
    }
    if let Cmd::Work(a) = cmd {
        return work(cli, home, a);
    }
    let c = Client::connect(home, cli.port_for(home)?)?;
    match cmd {
        Cmd::Create(a) => create(cli, home, &c, a),
        Cmd::Ls(a) => ls(cli, home, &c, a),
        Cmd::Show(a) => show(cli, home, &c, a),
        Cmd::File(a) => file(cli, &c, a),
        Cmd::Clip(a) => clip(cli, &c, a),
        Cmd::Diagnostics(a) => diagnostics(cli, &c, a),
        Cmd::Claim(a) => act(cli, &c, a, "claim", json!({})),
        Cmd::Renew(a) => act(cli, &c, a, "renew", json!({})),
        Cmd::Release(a) => act(cli, &c, a, "release", json!({})),
        Cmd::Reply(a) => {
            let body = text_or_stdin(&a.body)?;
            if body.trim().is_empty() {
                bail!("invalid_args: the reply must not be empty");
            }
            act(cli, &c, &a.act, "comments", json!({"body": body}))
        }
        Cmd::Fix(a) => {
            if a.summary.trim().is_empty() {
                bail!("invalid_args: --summary must not be empty");
            }
            let mut body = json!({"summary": a.summary});
            for (k, v) in [
                ("url", &a.url),
                ("commit", &a.commit),
                ("release", &a.release),
                ("verify_url", &a.verify_url),
                ("verify_after", &a.verify_after),
            ] {
                if let Some(v) = v {
                    body[k] = json!(v);
                }
            }
            if a.preview {
                body["preview"] = json!(true);
            }
            act(cli, &c, &a.act, "fix", body)
        }
        Cmd::Resolve(a) => {
            let body = match a.reason {
                Some(r) => json!({"reason": r.wire()}),
                None => json!({}),
            };
            act(cli, &c, &a.act, "resolve", body)
        }
        Cmd::Follow(_) | Cmd::Work(_) => unreachable!("handled above"),
    }
}

/// `clax queue create`: the queue made directly by hand, or, for an
/// agent (an agent channel, or a remote daemon's grant), a queue request
/// filed and waited on through the `queue_request` tool until it is
/// answered.
fn create(cli: &crate::Cli, home: &Home, c: &Client, a: &CreateArgs) -> anyhow::Result<()> {
    let env = match &a.write_env {
        Some(p) => {
            let p = std::path::absolute(p)?;
            clax_mcp::tools::open_env_file(&p)
                .with_context(|| format!("cannot append to {}", p.display()))?;
            Some(p)
        }
        None => None,
    };
    if c.agent || c.remote().is_some() {
        return request(cli, home, c, a, env);
    }
    if a.request.is_some() || a.no_wait {
        bail!(
            "invalid_args: --request and --no-wait are for an agent's request; by hand the queue is made at once"
        );
    }
    let mut body = json!({"name": a.name, "origins": a.origins});
    if let Some(see) = a.reporters_see {
        body["reporters_see"] = json!(see.wire());
    }
    let made = c.request_with(reqwest::Method::POST, "/api/queues", Some(&body), None, &[])?;
    let qid = made["queue"]["id"].as_str().unwrap_or_default().to_string();
    let grant = c.request_with(
        reqwest::Method::POST,
        &format!("/api/queues/{qid}/service-grants"),
        Some(&json!({"name": "clax queue create"})),
        None,
        &[],
    )?;
    let (token, key) = (
        grant["token"].as_str().unwrap_or_default(),
        grant["private_key"].as_str().unwrap_or_default(),
    );
    if let Some(p) = &env {
        clax_mcp::tools::append_env(p, &qid, token, key)
            .with_context(|| format!("cannot append to {}", p.display()))?;
    }
    if cli.json {
        let mut v = json!({"queue": made["queue"], "grant": grant["grant"]});
        match &env {
            Some(p) => v["wrote"] = json!(p.to_string_lossy()),
            None => {
                v["token"] = json!(token);
                v["private_key"] = json!(key);
            }
        }
        return print_json(&v);
    }
    println!("made queue {qid}: {}", term::clean_line(&a.name));
    print_grant(&qid, token, key, env.as_deref());
    Ok(())
}

/// The grant's lines: where they were written, or the variables
/// themselves.
fn print_grant(qid: &str, token: &str, key: &str, env: Option<&std::path::Path>) {
    let [q, t, k] = clax_mcp::tools::QUEUE_ENV_NAMES;
    match env {
        Some(p) => println!("wrote {q}, {t} and {k} to {}", p.display()),
        None => {
            println!("its service grant, shown this once (keep it in the app's secrets):");
            println!("{q}={qid}");
            println!("{t}={}", term::clean_line(token));
            println!("{k}={}", term::clean_line(key));
        }
    }
}

/// `clax queue create` for an agent: the request filed (or `--request`'s)
/// and waited on, call after call, until answered.
fn request(
    cli: &crate::Cli,
    home: &Home,
    c: &Client,
    a: &CreateArgs,
    env: Option<std::path::PathBuf>,
) -> anyhow::Result<()> {
    use clax_mcp::tools::{QueueRequestArgs, ReportersSeeArg};
    let write_env = env.as_ref().map(|p| p.to_string_lossy().into_owned());
    let mut args = match &a.request {
        Some(id) => {
            check_id(id, "request")?;
            QueueRequestArgs {
                request_id: Some(id.clone()),
                ..QueueRequestArgs::default()
            }
        }
        None => QueueRequestArgs {
            name: Some(a.name.clone()),
            origins: Some(a.origins.clone()),
            reporters_see: a.reporters_see.map(|s| match s {
                SeeArg::Own => ReportersSeeArg::Own,
                SeeArg::All => ReportersSeeArg::All,
            }),
            note: a.note.clone(),
            ..QueueRequestArgs::default()
        },
    };
    args.write_env = write_env.clone();
    // The first call files the request (or reads `--request`'s) and waits
    // a second at most, so that what the agent waits on is said at once.
    args.timeout_s = Some(clax_mcp::tools::MIN_WAIT_S);
    // Asked as the harness session this CLI runs in, when the local daemon
    // has one live, so the person sees which agent asks.
    let session = match c.remote() {
        None => super::remotes::own_session(c).ok().flatten(),
        Some(_) => None,
    };
    let mut told = false;
    let v = loop {
        let call = args.clone();
        let v = tools::call_on_in(c, home, session.clone(), |t| async move {
            t.queue_request(Parameters(call)).await
        })?;
        let id = v["request_id"].as_str().unwrap_or_default().to_string();
        if v["call_again"] != true {
            break v;
        }
        if !told {
            eprint!("{}", waiting_lines(c, &v, a, env.as_deref()));
            told = true;
        }
        if a.no_wait {
            break v;
        }
        args = QueueRequestArgs {
            request_id: Some(id),
            write_env: write_env.clone(),
            ..QueueRequestArgs::default()
        };
    };
    let id = cell(&v["request_id"]);
    let status = v["status"].as_str().unwrap_or_default().to_string();
    if told && status != "pending" {
        eprintln!("clax queue create: request {id} {status}");
    }
    let qid = v["request"]["queue_id"].as_str().unwrap_or_default();
    let next = (status == "approved" && clax_core::is_ulid(qid)).then(|| next_steps(c, qid));
    if cli.json {
        let mut out = without_feedback(v.clone());
        if let Some(n) = &next {
            out["next_steps"] = n.clone();
        }
        print_json(&out)?;
    } else {
        match status.as_str() {
            "pending" => println!("request {id} pending"),
            "approved" => {
                println!("approved: queue {qid}");
                match (v["token"].as_str(), v["private_key"].as_str()) {
                    (Some(t), Some(k)) => print_grant(qid, t, k, None),
                    _ if v["wrote"].is_string() => print_grant(qid, "", "", env.as_deref()),
                    _ => println!(
                        "its service grant was handed over before; your person can make another on the Queues page"
                    ),
                }
            }
            _ => {}
        }
        if let Some(n) = &next {
            eprint!("{}", next_lines(n));
        }
    }
    match RequestEnded::of(&id, &status) {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

/// What `clax queue create` says on stderr once an agent's request `v`
/// (the `queue_request` tool's result) waits: its ID, where the person
/// answers it (the inbox's address on daemon `c`, which carries no
/// credential), when it expires, and how to wait on it again.
fn waiting_lines(c: &Client, v: &Value, a: &CreateArgs, env: Option<&std::path::Path>) -> String {
    let id = cell(&v["request_id"]);
    let r = &v["request"];
    let url = c.browser_url(&format!("/inbox?queue_request={id}"));
    let opened = if v["opened"] == true {
        " (it was opened in their browser)"
    } else {
        ""
    };
    let again = match env {
        Some(p) => format!(
            "clax queue create --request {id} --write-env {}",
            p.display()
        ),
        None => format!("clax queue create --request {id}"),
    };
    let next = if a.no_wait {
        format!(
            "  Not waiting (--no-wait). Look at it once, taking the grant if approved: `{again} --no-wait`; wait for it: `{again}`\n"
        )
    } else {
        format!(
            "  Waiting for their answer; stopping leaves the request open: `{again}` waits again.\n"
        )
    };
    format!(
        "clax queue create: filed queue request {id} for \"{}\"\n  \
         It waits for your person's approval: they approve or deny it in Clax at {url}{opened}\n  \
         It expires at {}{}.\n{next}",
        term::clean_line(r["name"].as_str().unwrap_or(&a.name)),
        cell(&r["expires_at"]),
        expires_in(r["expires_at"].as_str()),
    )
}

/// The SDK package an app's code imports (`web/sdk/package.json`'s name).
pub const SDK_PACKAGE: &str = "@empathic/clax-client-sdk";

/// Where an agent goes next once queue `qid` is approved, on daemon `c`:
/// the queue's page (whose "Add it to your site" holds the install
/// snippets, filled for this queue), the overlay this daemon serves with
/// its module and types, and the SDK package. Addresses only: the
/// snippets themselves are the page's.
fn next_steps(c: &Client, qid: &str) -> Value {
    json!({
        "queue_page": c.browser_url(&format!("/queues/{qid}")),
        "overlay_js": c.browser_url("/_clax/overlay.js"),
        "overlay_mjs": c.browser_url("/_clax/overlay.mjs"),
        "overlay_dts": c.browser_url("/_clax/overlay.d.ts"),
        "sdk_package": SDK_PACKAGE,
        "token_backend": format!("{SDK_PACKAGE}/service"),
    })
}

/// [`next_steps`] as the lines `clax queue create` prints on stderr.
fn next_lines(n: &Value) -> String {
    format!(
        "clax queue create: next, wire the app to the queue:\n  \
         Install snippets for it: the queue's page, {} (Add it to your site)\n  \
         Overlay: {} (module {}, types {})\n  \
         SDK: {} in the page; ServiceClient from {} in the app's backend, with CLAX_QUEUE, CLAX_QUEUE_TOKEN and CLAX_QUEUE_KEY, mints each reporter's token\n",
        cell(&n["queue_page"]),
        cell(&n["overlay_js"]),
        cell(&n["overlay_mjs"]),
        cell(&n["overlay_dts"]),
        cell(&n["sdk_package"]),
        cell(&n["token_backend"]),
    )
}

/// ` (in N min)` until RFC 3339 `at`; empty when it does not read.
fn expires_in(at: Option<&str>) -> String {
    let Some(at) = at.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else {
        return String::new();
    };
    let mins = (at.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_minutes();
    if mins < 1 {
        " (in under a minute)".into()
    } else {
        format!(" (in {mins} min)")
    }
}

/// An agent's queue request answered without a queue: `main` prints it and
/// exits [`RequestEnded::code`].
#[derive(Debug)]
pub struct RequestEnded {
    pub id: String,
    pub status: String,
}

impl RequestEnded {
    /// Exit status of a denied request.
    pub const DENIED: i32 = 3;
    /// Exit status of a request that expired or was cancelled unanswered.
    pub const EXPIRED: i32 = 4;

    /// The ending of request `id` in `status`; `None` while it waits or
    /// once approved.
    fn of(id: &str, status: &str) -> Option<RequestEnded> {
        (!matches!(status, "pending" | "approved")).then(|| RequestEnded {
            id: id.to_string(),
            status: status.to_string(),
        })
    }

    /// The status the CLI exits with.
    pub fn code(&self) -> i32 {
        if self.status == "denied" {
            Self::DENIED
        } else {
            Self::EXPIRED
        }
    }
}

impl std::fmt::Display for RequestEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let why = match self.status.as_str() {
            "denied" => "your person denied it",
            "expired" => "nobody answered it in time: file a new one",
            "cancelled" => "the agent's access ended before an answer",
            _ => "it ended unanswered",
        };
        write!(
            f,
            "request_{}: queue request {} {}: {why}; no queue was made",
            term::clean_line(&self.status),
            term::clean_line(&self.id),
            term::clean_line(&self.status)
        )
    }
}

impl std::error::Error for RequestEnded {}

/// The queue `q` names, or `CLAX_QUEUE`'s; an error saying how to name one
/// when neither does, or when it is no queue ID.
fn queue_id(q: &QueueArg) -> anyhow::Result<String> {
    let Some(id) = q.queue.as_deref().filter(|s| !s.is_empty()) else {
        bail!(
            "no queue: pass --queue <ID> or set CLAX_QUEUE (`clax queue ls` without either lists your queues)"
        );
    };
    check_id(id, "queue")?;
    Ok(id.to_string())
}

fn check_id(id: &str, what: &str) -> anyhow::Result<()> {
    if clax_core::is_ulid(id) {
        Ok(())
    } else {
        bail!(
            "invalid_args: '{}' is not a {what} ID",
            term::clean_line(id)
        )
    }
}

/// `raw`, or stdin when it is `-`.
fn text_or_stdin(raw: &str) -> anyhow::Result<String> {
    if raw == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(raw.to_string())
    }
}

/// `v` pretty-printed, as every `--json` output is.
fn print_json(v: &Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

/// A tool's result without its `feedback`, which is empty: these
/// commands run the tools in no session.
fn without_feedback(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut()
        && o.get("feedback")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        o.remove("feedback");
    }
    v
}

fn ls(cli: &crate::Cli, home: &Home, c: &Client, a: &LsArgs) -> anyhow::Result<()> {
    if a.queue.queue.as_deref().is_none_or(str::is_empty) {
        if a.state.is_some() {
            bail!("--state lists one queue's reports: pass --queue <ID> or set CLAX_QUEUE");
        }
        let v = tools::call_on(c, home, |t| async move {
            t.queue_list(Parameters(QueueListArgs::default())).await
        })?;
        let v = without_feedback(v);
        if cli.json {
            return print_json(&v);
        }
        let queues = v["queues"].as_array().cloned().unwrap_or_default();
        if queues.is_empty() {
            println!("You are a member of no queue.");
            return Ok(());
        }
        let rows: Vec<Vec<String>> = queues
            .iter()
            .map(|q| {
                vec![
                    cell(&q["id"]),
                    cell(&q["role"]),
                    term::snippet(q["name"].as_str().unwrap_or(""), 60),
                ]
            })
            .collect();
        print_table(&["ID", "ROLE", "NAME"], &rows);
        return Ok(());
    }
    let qid = queue_id(&a.queue)?;
    let state: Option<ReportStateArg> = a.state.map(Into::into);
    let mut reports = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let args = QueueListArgs {
            queue: Some(qid.clone()),
            state,
            cursor: cursor.clone(),
        };
        let v = tools::call_on(
            c,
            home,
            |t| async move { t.queue_list(Parameters(args)).await },
        )?;
        reports.extend(v["reports"].as_array().cloned().unwrap_or_default());
        match v["next"].as_str() {
            Some(n) if Some(n) != cursor.as_deref() => cursor = Some(n.to_string()),
            _ => break,
        }
    }
    if cli.json {
        return print_json(&json!({"queue": qid, "reports": reports}));
    }
    if reports.is_empty() {
        println!("No reports.");
        return Ok(());
    }
    let now = chrono::Utc::now();
    let rows: Vec<Vec<String>> = reports
        .iter()
        .map(|r| {
            vec![
                cell(&r["id"]),
                cell(&r["state"]),
                release_of(&r["context_summary"]["release"]),
                term::age(r["created_at"].as_str().unwrap_or(""), now),
                term::snippet(r["comments"][0]["body"].as_str().unwrap_or(""), 60),
            ]
        })
        .collect();
    print_table(&["ID", "STATE", "RELEASE", "AGE", "NOTE"], &rows);
    Ok(())
}

/// A string field of a daemon answer for a table cell, cleaned; `-` when
/// absent.
fn cell(v: &Value) -> String {
    match v.as_str() {
        Some(s) if !s.is_empty() => term::clean_line(s),
        _ => "-".into(),
    }
}

/// A context's `release` as one word: its version, else its ID, else its
/// commit's first 12 characters; `-` without one.
fn release_of(r: &Value) -> String {
    let pick = r["version"]
        .as_str()
        .or_else(|| r["id"].as_str())
        .map(str::to_string)
        .or_else(|| r["commit"].as_str().map(|c| c.chars().take(12).collect()));
    match pick {
        Some(s) if !s.is_empty() => term::snippet(&s, 24),
        _ => "-".into(),
    }
}

/// Prints `rows` under `header` in columns two spaces apart, the last
/// column unpadded.
fn print_table(header: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let last = cells.len() - 1;
        let mut out = String::new();
        for (i, c) in cells.into_iter().enumerate() {
            out.push_str(c);
            if i < last {
                let pad = widths[i] + 2 - c.chars().count();
                out.push_str(&" ".repeat(pad));
            }
        }
        println!("{}", out.trim_end());
    };
    line(header.to_vec());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
}

fn show(cli: &crate::Cli, home: &Home, c: &Client, a: &ReportArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    check_id(&a.report, "report")?;
    let args = QueueReportArgs {
        queue: qid,
        report_id: a.report.clone(),
    };
    let v = without_feedback(tools::call_on(c, home, |t| async move {
        t.queue_get(Parameters(args)).await
    })?);
    if cli.json {
        return print_json(&v);
    }
    let r = &v["report"];
    let now = chrono::Utc::now();
    println!(
        "{}  {}",
        term::snippet(r["artifact"]["title"].as_str().unwrap_or(""), 80),
        cell(&r["artifact"]["url"])
    );
    let mut state = format!("report {}  {}", cell(&r["id"]), cell(&r["state"]));
    if let Some(reason) = r["resolve_reason"].as_str() {
        state.push_str(&format!(" ({})", term::clean_line(reason)));
    }
    if let Some(holder) = r["claim"]["holder_name"].as_str() {
        state.push_str(&format!(
            "  claimed by {} until {}",
            term::clean_line(holder),
            cell(&r["claim"]["expires_at"])
        ));
    }
    println!("{state}");
    println!(
        "filed {} by {}",
        term::ago(r["created_at"].as_str().unwrap_or(""), now),
        cell(&r["reporter_id"])
    );
    let ctx = &r["context"];
    if ctx.is_object() {
        let env = &ctx["environment"];
        let mut parts = vec![format!("release {}", release_of(&ctx["release"]))];
        if let Some(u) = env["url"].as_str() {
            parts.push(term::clean_line(u));
        }
        if let (Some(w), Some(h)) = (env["viewport"]["w"].as_f64(), env["viewport"]["h"].as_f64()) {
            parts.push(format!("{w}x{h}"));
        }
        if let Some(m) = ctx["capture"]["mode"].as_str() {
            parts.push(format!("{} capture", term::clean_line(m)));
        }
        println!("context: {}", parts.join("  "));
        if let Some(flags) = ctx["flags"].as_object().filter(|f| !f.is_empty()) {
            let f: Vec<String> = flags
                .iter()
                .map(|(k, v)| term::clean_line(&format!("{k}={v}")))
                .collect();
            println!("flags: {}", f.join(" "));
        }
    }
    println!();
    for cm in r["comments"].as_array().into_iter().flatten() {
        let mut head = format!(
            "{} ({}, {})",
            term::clean_line(cm["author_name"].as_str().unwrap_or("")),
            cell(&cm["author_kind"]),
            term::ago(cm["created_at"].as_str().unwrap_or(""), now)
        );
        if let Some(n) = cm["capture"].as_u64() {
            head.push_str(&format!(" [reopen, capture {n}]"));
        }
        println!("{head}");
        for l in term::clean_text(cm["body"].as_str().unwrap_or("")).lines() {
            println!("  {l}");
        }
    }
    let fixes = r["fixes"].as_array().cloned().unwrap_or_default();
    if !fixes.is_empty() {
        println!();
        println!("fixes:");
        for f in &fixes {
            let mut line = format!(
                "  #{} {}: {}",
                f["n"],
                cell(&f["outcome"]),
                term::snippet(f["summary"].as_str().unwrap_or(""), 80)
            );
            if let Some(u) = f["url"].as_str() {
                line.push_str(&format!("  {}", term::clean_line(u)));
            }
            println!("{line}");
        }
    }
    println!();
    let d = &v["diagnostics"];
    match d["capture"].as_u64() {
        Some(n) => println!(
            "diagnostics: {} lines, capture {n} (clax queue diagnostics {})",
            d["lines"].as_array().map_or(0, Vec::len),
            cell(&r["id"])
        ),
        None => println!("diagnostics: none"),
    }
    if let Some(note) = d["note"].as_str() {
        println!("  {}", term::clean_line(note));
    }
    match v["clip"]["capture"].as_u64() {
        Some(n) => println!("clip: capture {n} (clax queue clip {})", cell(&r["id"])),
        None => println!("clip: none"),
    }
    println!();
    println!("{}", cell(&v["note"]));
    Ok(())
}

/// Report `tid` of queue `qid`, through the tools' client.
fn report(c: &Client, qid: &str, tid: &str) -> anyhow::Result<Value> {
    let (q, t) = (qid.to_string(), tid.to_string());
    let v = tools::daemon(c, None, |d| async move { d.queue_report(&q, &t).await })?
        .map_err(tools::client_error)?;
    Ok(v["report"].clone())
}

/// The capture of `report` to read: `asked` when given, else the latest
/// for which `has` holds of the reopen's comment (or, for the filing,
/// of the report); `None` when none does.
fn latest_capture(report: &Value, has: impl Fn(&Value) -> bool) -> Option<u64> {
    let reopen = report["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| has(c))
        .filter_map(|c| c["capture"].as_u64())
        .max();
    reopen.or_else(|| has(report).then_some(0))
}

/// The route below the report's of capture `n`'s clip of `report`:
/// `/clip` for the filing, `/comments/<cid>/clip` for a reopen; `None`
/// when that capture has no clip.
fn clip_tail(report: &Value, n: u64) -> Option<String> {
    if n == 0 {
        return (report["has_clip"] == true).then(|| "/clip".into());
    }
    report["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["capture"].as_u64() == Some(n) && c["has_clip"] == true)
        .and_then(|c| c["id"].as_str())
        .map(|cid| format!("/comments/{cid}/clip"))
}

fn clip(cli: &crate::Cli, c: &Client, a: &ClipArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.at.queue)?;
    let tid = &a.at.report;
    check_id(tid, "report")?;
    let r = report(c, &qid, tid)?;
    let n = match a.at.capture {
        Some(n) => n,
        None => latest_capture(&r, |v| v["has_clip"] == true)
            .ok_or_else(|| anyhow!("no_clip: report {tid} has no clip"))?,
    };
    let tail = clip_tail(&r, n)
        .ok_or_else(|| anyhow!("no_clip: capture {n} of report {tid} has no clip"))?;
    let path = format!("/api/queues/{qid}/reports/{tid}{tail}");
    let png = tools::daemon(c, None, |d| async move { d.png_at(&path).await })?
        .map_err(tools::client_error)?;
    let out = a.output.clone().unwrap_or_else(|| format!("{tid}.png"));
    if out == "-" {
        let mut stdout = std::io::stdout();
        stdout.write_all(&png)?;
        stdout.flush()?;
        return Ok(());
    }
    std::fs::write(&out, &png).with_context(|| format!("writing {out}"))?;
    if cli.json {
        return print_json(&json!({
            "queue": qid, "report_id": tid, "capture": n, "path": out, "bytes": png.len()
        }));
    }
    println!("wrote {out} (capture {n}, {} bytes)", png.len());
    Ok(())
}

fn diagnostics(cli: &crate::Cli, c: &Client, a: &CaptureArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    let tid = &a.report;
    check_id(tid, "report")?;
    let n = match a.capture {
        Some(n) => Some(n),
        None => latest_capture(&report(c, &qid, tid)?, |v| {
            v["diagnostics_lines"].as_u64().unwrap_or(0) > 0
        }),
    };
    let lines = match n {
        Some(n) => {
            let (q, t) = (qid.clone(), tid.clone());
            let v = tools::daemon(
                c,
                None,
                |d| async move { d.queue_diagnostics(&q, &t, n).await },
            )?
            .map_err(tools::client_error)?;
            v["lines"].as_array().cloned().unwrap_or_default()
        }
        None => Vec::new(),
    };
    if cli.json {
        return print_json(&json!({
            "queue": qid, "report_id": tid, "capture": n, "lines": lines
        }));
    }
    for l in &lines {
        println!(
            "{}  {}  {}  {}",
            cell(&l["at"]),
            cell(&l["level"]),
            cell(&l["kind"]),
            term::clean_line(l["text"].as_str().unwrap_or(""))
        );
    }
    Ok(())
}

/// What a queue write's `no_session` error adds: what a session is, where
/// one comes from, and how to name it.
pub const NO_SESSION_HELP: &str = "Filing, claiming, renewing, releasing, replying, fixing and resolving act as a live Clax agent session: \
     it holds the claim's 10-minute lease and is named as the author of what it writes. \
     A harness with the Clax plugin registers one when its session starts (`clax init` installs the plugins; a session started before that has none), \
     and a command run in that harness's shell finds it. \
     Elsewhere, name a live one: --session <ID> (`clax status --json` shows it as session.id), \
     or --agent <harness> --harness-session <the harness's session ID>. \
     Reading the queue (`clax queue ls`, `clax queue show`) needs no session.";

/// The session `who` names (or `GROK_SESSION_ID`, inside Grok Build), as
/// the daemon `c` knows it; `None` when nothing names one.
fn session(c: &Client, who: &SessionArgs) -> anyhow::Result<Option<InSession>> {
    let Some(target) = feedback::target(who, |k| std::env::var(k).ok()) else {
        // Nothing names one: the live session of the harness this CLI runs
        // under, on the local daemon, as `clax remote request` finds it.
        if c.remote().is_some() {
            return Ok(None);
        }
        return Ok(super::remotes::own_session(c)
            .ok()
            .flatten()
            .map(|id| InSession::new(id, None)));
    };
    let cred = feedback::credential(c, &target)?;
    let id = match &target {
        Target::Session(s) => s.clone(),
        Target::Harness(h, id) => {
            let found = if c.remote().is_some() && cred.is_none() {
                None
            } else {
                feedback::live_session(c, h, id, cred.as_ref())?
            };
            found.ok_or_else(|| {
                anyhow!(
                    "no_session: no live Clax session for {h} session {}. {NO_SESSION_HELP}",
                    term::clean_line(id)
                )
            })?
        }
    };
    Ok(Some(InSession::new(id, cred.as_ref())))
}

/// A queue write's error, a `no_session` one with [`NO_SESSION_HELP`].
fn write_error(e: ClientError) -> anyhow::Error {
    let no_session = matches!(&e, ClientError::Api { error, .. } if error["code"] == "no_session");
    let e = tools::client_error(e);
    if no_session {
        e.context(NO_SESSION_HELP)
    } else {
        e
    }
}

/// Files the report `a` gives into its queue, in the session it names;
/// prints the route's answer (`--json`) or the report's ID and address.
fn file(cli: &crate::Cli, c: &Client, a: &FileArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    if a.title.trim().is_empty() {
        bail!("invalid_args: the title must not be empty");
    }
    let text = text_or_stdin(&a.body)?;
    if text.trim().is_empty() {
        bail!("invalid_args: the report must not be empty");
    }
    let mut body = json!({"title": a.title, "body": text});
    if let Some(u) = &a.url {
        body["url"] = json!(u);
    }
    if let Some(x) = &a.external_id {
        body["external_id"] = json!(x);
    }
    if let Some(m) = &a.metadata {
        let m: serde_json::Map<String, Value> = serde_json::from_str(m)
            .map_err(|e| anyhow!("invalid_args: --metadata must be a JSON object: {e}"))?;
        body["metadata"] = Value::Object(m);
    }
    let s = session(c, &a.who)?;
    let v = tools::daemon(
        c,
        s.as_ref(),
        |d| async move { d.queue_file(&qid, &body).await },
    )?
    .map_err(write_error)?;
    if cli.json {
        return print_json(&v);
    }
    println!("filed {}: {}", cell(&v["report"]["id"]), cell(&v["url"]));
    Ok(())
}

/// `action` (`claim`, `renew`, `release`, `comments`, `fix`, `resolve`)
/// with `body` on the report `a` names, in the session it names; prints
/// the route's answer (`--json`) or a line saying what changed.
fn act(cli: &crate::Cli, c: &Client, a: &ActArgs, action: &str, body: Value) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    check_id(&a.report, "report")?;
    let s = session(c, &a.who)?;
    let (q, t, act) = (qid.clone(), a.report.clone(), action.to_string());
    let v = tools::daemon(c, s.as_ref(), |d| async move {
        d.queue_report_action(&q, &t, &act, &body).await
    })?
    .map_err(write_error)?;
    if cli.json {
        return print_json(&v);
    }
    let r = &v["report"];
    let tid = term::clean_line(&a.report);
    match action {
        "claim" => println!(
            "claimed {tid} until {} (fence {})",
            cell(&v["expires_at"]),
            v["fence"]
        ),
        "renew" => println!("renewed {tid} until {}", cell(&v["expires_at"])),
        "release" => println!("released {tid}: {}", cell(&r["state"])),
        "comments" => println!("replied on {tid} (comment {})", cell(&v["comment"]["id"])),
        "fix" => {
            println!("proposed a fix for {tid}: {}", cell(&r["state"]));
            let t = &v["ticket"];
            if t.is_object() {
                println!(
                    "fix ticket, shown once (set CLAX_FIX_TICKET on the preview deployment; \
                     it ends {} or at the fix's verdict): {}",
                    cell(&t["expires_at"]),
                    cell(&t["token"])
                );
            }
        }
        _ => println!(
            "resolved {tid}: {} ({})",
            cell(&r["state"]),
            cell(&r["resolve_reason"])
        ),
    }
    Ok(())
}

/// The JSON line `queue follow` prints for notice `n` when it is of queue
/// `qid`: `{event, queue, report_id, title, url}` and `reopened_by` and
/// `released_by` when present; `None` for a notice of anything else.
fn event_line(n: &Value, qid: &str) -> Option<Value> {
    if n["queue_id"].as_str() != Some(qid) {
        return None;
    }
    let mut e = json!({
        "event": n["event"].as_str().unwrap_or("comment"),
        "queue": qid,
        "report_id": n["thread_id"],
        "title": n["title"],
        "url": n["url"],
    });
    if let Some(by) = n["reopened_by"].as_str() {
        e["reopened_by"] = json!(by);
    }
    if let Some(by) = n["released_by"].as_str() {
        e["released_by"] = json!(by);
    }
    Some(e)
}

fn follow(home: &Home, a: &FollowArgs) -> anyhow::Result<()> {
    let qid = match a.queue_id.as_deref().filter(|s| !s.is_empty()) {
        Some(q) => {
            check_id(q, "queue")?;
            q.to_string()
        }
        None => queue_id(&a.queue)?,
    };
    let Some(target) = feedback::target(&a.who, |k| std::env::var(k).ok()) else {
        eprintln!(
            "clax queue follow: no session: pass --session, or --agent with --harness-session, or run it inside Grok Build (GROK_SESSION_ID)"
        );
        std::process::exit(2);
    };
    let pace = Pace {
        poll: Duration::from_secs(a.poll_secs.max(1)),
        grace: Duration::from_secs(a.grace_secs),
    };
    let mut stdout = std::io::stdout();
    let mut told = false;
    let followed = feedback::follow(
        home,
        &target,
        &pace,
        Some(qid.as_str()),
        |c, sid, cred| {
            let q = qid.clone();
            let s = InSession::new(sid.to_string(), cred);
            match tools::daemon(
                c,
                Some(&s),
                |d| async move { d.queue_watch(&q, true).await },
            )? {
                Ok(()) => {
                    // Once: from here a report filed or reopened reaches
                    // this follower.
                    if !told {
                        eprintln!(
                            "clax queue follow: watching queue {} as session {}",
                            term::clean_line(&qid),
                            term::clean_line(sid)
                        );
                        told = true;
                    }
                    Ok(Ready::Yes)
                }
                Err(ClientError::Api { error, .. })
                    if feedback::gone_code(error["code"].as_str().unwrap_or("")) =>
                {
                    Ok(Ready::Gone)
                }
                Err(e @ ClientError::Api { .. }) => Err(tools::client_error(e)),
                Err(_) => Ok(Ready::Retry),
            }
        },
        |v| {
            let mut printed = 0;
            for n in v["notices"].as_array().into_iter().flatten() {
                if let Some(e) = event_line(n, &qid) {
                    writeln!(stdout, "{}", serde_json::to_string(&e)?)?;
                    printed += 1;
                }
            }
            stdout.flush()?;
            Ok(a.once && printed > 0)
        },
    );
    if let Err(e) = followed {
        eprintln!("clax queue follow: {e:#}");
        std::process::exit(1);
    }
    Ok(())
}

/// What a worker program's run asks `clax queue work` to do with the
/// report it was handed.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// Propose a fix: the fix route's body.
    Fix(Value),
    /// Resolve the report: the resolve route's body.
    Resolve(Value),
    /// Release the claim, and why.
    Release(String),
}

/// The fields of a program's `fix` that the fix route takes.
const FIX_FIELDS: [&str; 6] = [
    "summary",
    "url",
    "commit",
    "release",
    "verify_url",
    "verify_after",
];

/// The reasons a program's `resolve` may give, as the resolve route takes
/// them.
const RESOLVE_REASONS: [&str; 5] = ["fixed", "duplicate", "wontfix", "cannot_reproduce", "other"];

/// What a program's run asks for: the reply to post first, when its answer
/// carries one, and the [`Outcome`]. `ok` is whether it exited 0 and
/// `stdout` what it printed: one JSON object with `fix` or `resolve` (not
/// both). A failed run, or any other answer, releases the claim.
fn outcome(ok: bool, stdout: &str) -> (Option<String>, Outcome) {
    let release = |why: &str| (None, Outcome::Release(why.to_string()));
    if !ok {
        return release("the program failed");
    }
    let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) else {
        return release("the program's answer is not one JSON object");
    };
    if !v.is_object() {
        return release("the program's answer is not one JSON object");
    }
    let reply = v["reply"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    match (v["fix"].as_object(), v["resolve"].as_object()) {
        (Some(_), Some(_)) => release("the program's answer has both fix and resolve"),
        (Some(fix), None) => {
            if fix
                .get("summary")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
            {
                return release("the program's fix has no summary");
            }
            let mut body = json!({});
            for k in FIX_FIELDS {
                match fix.get(k) {
                    Some(Value::String(s)) => body[k] = json!(s),
                    Some(Value::Null) | None => {}
                    Some(_) => return release("a field of the program's fix is not text"),
                }
            }
            (reply, Outcome::Fix(body))
        }
        (None, Some(resolve)) => match resolve.get("reason") {
            None | Some(Value::Null) => (reply, Outcome::Resolve(json!({}))),
            Some(Value::String(r)) if RESOLVE_REASONS.contains(&r.as_str()) => {
                (reply, Outcome::Resolve(json!({"reason": r})))
            }
            Some(_) => release("the program's resolve reason is not one the queue takes"),
        },
        (None, None) => release("the program's answer has no fix and no resolve"),
    }
}

/// The IDs of the reports on `page`, a page of the reports route's answer
/// (`{reports, next}`), in its order.
fn report_ids(page: &Value) -> Vec<String> {
    page["reports"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["id"].as_str().map(str::to_string))
        .collect()
}

/// The JSON line `queue work` prints for report `tid` of queue `qid`:
/// `{event, queue, report_id}` and the fields of `more`.
fn work_line(event: &str, qid: &str, tid: &str, more: &Value) -> Value {
    let mut line = json!({"event": event, "queue": qid, "report_id": tid});
    if let (Some(l), Some(m)) = (line.as_object_mut(), more.as_object()) {
        for (k, v) in m {
            l.insert(k.clone(), v.clone());
        }
    }
    line
}

/// Prints [`work_line`] on stdout.
fn emit(event: &str, qid: &str, tid: &str, more: &Value) -> anyhow::Result<()> {
    let mut out = std::io::stdout();
    writeln!(
        out,
        "{}",
        serde_json::to_string(&work_line(event, qid, tid, more))?
    )?;
    out.flush()?;
    Ok(())
}

/// The code of a route's refusal, when `e` is one.
fn refusal_code(e: &ClientError) -> Option<String> {
    match e {
        ClientError::Api { error, .. } => error["code"].as_str().map(str::to_string),
        _ => None,
    }
}

/// What a program's run left: whether it exited 0, and its stdout.
struct Ran {
    ok: bool,
    stdout: String,
}

/// Runs the program of `a` for report `tid` of queue `qid`, with `input`
/// as JSON on its stdin, calling `renew` every `a.renew_secs` while it
/// runs. `None` when `renew` said the claim is gone: the program is then
/// stopped.
fn run_program(
    a: &WorkArgs,
    qid: &str,
    tid: &str,
    input: &Value,
    mut renew: impl FnMut() -> bool,
) -> anyhow::Result<Option<Ran>> {
    let Some((program, args)) = a.run.split_first() else {
        bail!("invalid_args: name the program after `--`");
    };
    let mut child = Command::new(program)
        .args(args)
        .env("CLAX_QUEUE", qid)
        .env("CLAX_REPORT", tid)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not start {}", term::clean_line(program)))?;
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        bail!("the program's pipes could not be opened");
    };
    let bytes = serde_json::to_vec(input)?;
    // Each pipe on a thread of its own: a program that answers before it
    // has read the whole report must not block on either.
    let feed = std::thread::spawn(move || {
        let _ = stdin.write_all(&bytes);
    });
    let read = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let every = Duration::from_secs(a.renew_secs.max(1));
    let mut renewed = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if renewed.elapsed() >= every {
            if !renew() {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
            renewed = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let _ = feed.join();
    Ok(Some(Ran {
        ok: status.success(),
        stdout: read.join().unwrap_or_default(),
    }))
}

/// How one report's turn ended.
#[derive(Debug, PartialEq)]
enum Worked {
    /// A fix was proposed or the report resolved.
    Done,
    /// The claim was released or lost: not taken again this run.
    Left,
    /// The claim was refused: the report is another's, or closed.
    NotOurs,
}

/// Works report `tid` of queue `qid` in session `s`: claims it, runs the
/// program of `a` on it, and does what the program answers, printing the
/// report's line.
fn work_one(
    c: &Client,
    s: &InSession,
    a: &WorkArgs,
    qid: &str,
    tid: &str,
) -> anyhow::Result<Worked> {
    let call =
        |action: &'static str, body: Value| -> anyhow::Result<clax_mcp::client::Result<Value>> {
            let (q, t) = (qid.to_string(), tid.to_string());
            tools::daemon(c, Some(s), |d| async move {
                d.queue_report_action(&q, &t, action, &body).await
            })
        };
    if let Err(e) = call("claim", json!({}))? {
        let Some(code) = refusal_code(&e) else {
            return Err(tools::client_error(e));
        };
        emit("skipped", qid, tid, &json!({"code": code}))?;
        return Ok(Worked::NotOurs);
    }
    let (q, t) = (qid.to_string(), tid.to_string());
    let report = tools::daemon(c, Some(s), |d| async move { d.queue_report(&q, &t).await })?;
    let ran = match report {
        Ok(report) => run_program(a, qid, tid, &report, || {
            matches!(call("renew", json!({})), Ok(Ok(_)))
        }),
        Err(e) => Err(tools::client_error(e)),
    };
    let (reply, outcome) = match ran {
        Ok(Some(ran)) => outcome(ran.ok, &ran.stdout),
        Ok(None) => {
            emit("lost", qid, tid, &json!({}))?;
            return Ok(Worked::Left);
        }
        Err(e) => (None, Outcome::Release(format!("{e:#}"))),
    };
    if let Some(text) = reply
        && let Err(e) = call("comments", json!({"body": text}))?
    {
        eprintln!(
            "clax queue work: report {}: the reply was not posted: {:#}",
            term::clean_line(tid),
            tools::client_error(e)
        );
    }
    let (action, body, event) = match outcome {
        Outcome::Fix(body) => ("fix", body, "fix_proposed"),
        Outcome::Resolve(body) => ("resolve", body, "resolved"),
        Outcome::Release(reason) => {
            let _ = call("release", json!({}))?;
            emit("released", qid, tid, &json!({"reason": reason}))?;
            return Ok(Worked::Left);
        }
    };
    match call(action, body)? {
        Ok(_) => {
            emit(event, qid, tid, &json!({}))?;
            Ok(Worked::Done)
        }
        Err(e) => {
            let reason = format!("{:#}", tools::client_error(e));
            let _ = call("release", json!({}))?;
            emit("released", qid, tid, &json!({"reason": reason}))?;
            Ok(Worked::Left)
        }
    }
}

/// [`work_one`], keeping the run going: a report left or failed joins
/// `left`, and a failure is said on stderr.
fn work_report(
    c: &Client,
    s: &InSession,
    a: &WorkArgs,
    qid: &str,
    tid: &str,
    left: &mut HashSet<String>,
) {
    match work_one(c, s, a, qid, tid) {
        Ok(Worked::Done | Worked::NotOurs) => {}
        Ok(Worked::Left) => {
            left.insert(tid.to_string());
        }
        Err(e) => {
            left.insert(tid.to_string());
            eprintln!("clax queue work: report {}: {e:#}", term::clean_line(tid));
        }
    }
}

/// Works every report of queue `qid` that is open now, oldest first, but
/// those in `left`. The reports are listed whole before the first is
/// worked, so working one does not move the pages under the listing.
fn drain(
    c: &Client,
    s: &InSession,
    a: &WorkArgs,
    qid: &str,
    left: &mut HashSet<String>,
) -> anyhow::Result<()> {
    let mut ids = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let (q, cur) = (qid.to_string(), cursor.clone());
        let page = tools::daemon(c, Some(s), |d| async move {
            d.queue_reports(&q, Some("open"), cur.as_deref()).await
        })?
        .map_err(tools::client_error)?;
        ids.extend(report_ids(&page));
        match page["next"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    for tid in ids {
        if !left.contains(&tid) {
            work_report(c, s, a, qid, &tid, left);
        }
    }
    Ok(())
}

/// The harness name of a session made by hand, under no harness
/// (`clax_server::routes::sessions::BY_HAND_HARNESS`).
const BY_HAND_HARNESS: &str = "clax";

/// Registers a session of this process's own on the daemon of `home`, for
/// a worker no harness runs, and answers its ID. It carries this process's
/// PID, so the daemon ends it once the process is gone.
///
/// # Errors
/// `no_session` on another machine's Clax, where a session is its
/// grant's: name one there.
fn own_work_session(cli: &crate::Cli, home: &Home) -> anyhow::Result<String> {
    let c = Client::connect(home, cli.port_for(home)?)?;
    if c.remote().is_some() {
        bail!(
            "no_session: on another machine's Clax, name the session to work in. {NO_SESSION_HELP}"
        );
    }
    let reg = clax_core::RegisterSession {
        harness: BY_HAND_HARNESS.to_string(),
        cwd: std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default(),
        pid: Some(std::process::id()),
        ..Default::default()
    };
    let (session, _) = tools::daemon(&c, None, |d| async move { d.register_session(&reg).await })?
        .map_err(tools::client_error)?;
    Ok(session.id)
}

fn work(cli: &crate::Cli, home: &Home, a: &WorkArgs) -> anyhow::Result<()> {
    let qid = match a.queue_id.as_deref().filter(|s| !s.is_empty()) {
        Some(q) => {
            check_id(q, "queue")?;
            q.to_string()
        }
        None => queue_id(&a.queue)?,
    };
    // With no session named, the worker registers one of its own: it
    // needs no harness, and the session ends with this process.
    let target = match feedback::target(&a.who, |k| std::env::var(k).ok()) {
        Some(t) => t,
        None => Target::Session(own_work_session(cli, home)?),
    };
    if a.once {
        let c = Client::connect(home, cli.port_for(home)?)?;
        let s = match &target {
            Target::Session(id) if a.who.session.is_none() => InSession::new(id.clone(), None),
            _ => session(&c, &a.who)?.ok_or_else(|| anyhow!("no_session: {NO_SESSION_HELP}"))?,
        };
        return drain(&c, &s, a, &qid, &mut HashSet::new());
    }
    let pace = Pace {
        poll: Duration::from_secs(a.poll_secs.max(1)),
        grace: Duration::from_secs(a.grace_secs),
    };
    // The session being followed, and the reports this run released.
    let current: RefCell<Option<InSession>> = RefCell::new(None);
    let left: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    let mut told = false;
    let followed = feedback::follow(
        home,
        &target,
        &pace,
        Some(qid.as_str()),
        |c, sid, cred| {
            let q = qid.clone();
            let s = InSession::new(sid.to_string(), cred);
            match tools::daemon(
                c,
                Some(&s),
                |d| async move { d.queue_watch(&q, true).await },
            )? {
                Ok(()) => {
                    if !told {
                        eprintln!(
                            "clax queue work: working queue {} as session {}",
                            term::clean_line(&qid),
                            term::clean_line(sid)
                        );
                        told = true;
                    }
                    // The queue is watched from here, so a report filed
                    // while the ones already open are worked still
                    // arrives as a notice.
                    if let Err(e) = drain(c, &s, a, &qid, &mut left.borrow_mut()) {
                        eprintln!("clax queue work: {e:#}");
                    }
                    *current.borrow_mut() = Some(s);
                    Ok(Ready::Yes)
                }
                Err(ClientError::Api { error, .. })
                    if feedback::gone_code(error["code"].as_str().unwrap_or("")) =>
                {
                    Ok(Ready::Gone)
                }
                Err(e @ ClientError::Api { .. }) => Err(tools::client_error(e)),
                Err(_) => Ok(Ready::Retry),
            }
        },
        |v| {
            let current = current.borrow();
            let (Some(s), Some(c)) = (
                current.as_ref(),
                Client::discover(home).map(Client::agent_channel),
            ) else {
                return Ok(false);
            };
            for n in v["notices"].as_array().into_iter().flatten() {
                let Some(e) = event_line(n, &qid) else {
                    continue;
                };
                let Some(tid) = e["report_id"].as_str() else {
                    continue;
                };
                if matches!(e["event"].as_str(), Some("filed" | "reopened")) {
                    let mut left = left.borrow_mut();
                    left.remove(tid);
                    work_report(&c, s, a, &qid, tid, &mut left);
                }
            }
            Ok(false)
        },
    );
    if let Err(e) = followed {
        eprintln!("clax queue work: {e:#}");
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_request_ends_with_3_when_denied_and_4_when_unanswered() {
        assert!(RequestEnded::of("r", "pending").is_none());
        assert!(RequestEnded::of("r", "approved").is_none());
        let code = |s| RequestEnded::of("r", s).unwrap().code();
        assert_eq!(code("denied"), 3);
        assert_eq!(code("expired"), 4);
        assert_eq!(code("cancelled"), 4);
        assert_eq!(
            RequestEnded::of("01J", "expired").unwrap().to_string(),
            "request_expired: queue request 01J expired: nobody answered it in time: file a new one; no queue was made"
        );
    }

    #[test]
    fn latest_capture_prefers_the_newest_reopen_then_the_filing() {
        let r = json!({
            "has_clip": true,
            "diagnostics_lines": 3,
            "comments": [
                {"id": "c0"},
                {"id": "c1", "capture": 1, "has_clip": true},
                {"id": "c2", "capture": 2, "diagnostics_lines": 4},
            ]
        });
        assert_eq!(latest_capture(&r, |v| v["has_clip"] == true), Some(1));
        assert_eq!(
            latest_capture(&r, |v| v["diagnostics_lines"].as_u64().unwrap_or(0) > 0),
            Some(2)
        );
        assert_eq!(clip_tail(&r, 0).as_deref(), Some("/clip"));
        assert_eq!(clip_tail(&r, 1).as_deref(), Some("/comments/c1/clip"));
        assert_eq!(clip_tail(&r, 2), None);
        let bare = json!({"has_clip": false, "comments": []});
        assert_eq!(latest_capture(&bare, |v| v["has_clip"] == true), None);
    }

    #[test]
    fn follow_prints_only_its_queues_notices() {
        let q = "01JQUEUE00000000000000000Q";
        let wake = json!({"queue_id": q, "event": "reopened", "thread_id": "t1",
            "title": "Invoice", "url": "https://x/a", "reopened_by": "Ada for its reporter"});
        assert_eq!(
            event_line(&wake, q).unwrap(),
            json!({"event": "reopened", "queue": q, "report_id": "t1", "title": "Invoice",
                "url": "https://x/a", "reopened_by": "Ada for its reporter"})
        );
        let comment = json!({"queue_id": q, "thread_id": "t1", "title": "I", "url": "u"});
        assert_eq!(event_line(&comment, q).unwrap()["event"], "comment");
        assert!(event_line(&json!({"thread_id": "t2"}), q).is_none());
        assert!(event_line(&json!({"queue_id": "other", "event": "filed"}), q).is_none());
    }

    /// `GET /api/queues/<qid>/reports?state=open` as clax 0.7.1 answered
    /// it on a scratch home on 2026-12-01: one report reopened after a
    /// rejected fix, then two filed after it.
    const OPEN_PAGE: &str = r##"{"next":null,"reports":[{"anchor":{"custom_name":null,"file":"index.html","html_hash":null,"kind":"element","prefix":null,"quote":null,"rect":null,"selector":"#pay","suffix":null},"artifact":{"external_id":"http://localhost:5199/checkout","id":"v5dn6v30f68g","metadata":null,"metadata_version":1,"revision":null,"title":"Checkout","url":"http://localhost:5199/checkout"},"claim":null,"comments":[{"author_kind":"reporter","author_name":"trial-user-1","body":"The Pay button label reads 'Pya' instead of 'Pay'.","created_at":"2026-12-01T19:31:18.586Z","id":"01M8SHE3DTCNEZHPE21S37RTVQ"},{"author_kind":"agent","author_name":"claude","body":"Looking at the Pay label now.","created_at":"2026-12-01T19:31:38.082Z","id":"01M8SHEPF2D0BVQKD0X18DS285"},{"author_kind":"agent","author_name":"claude","body":"Corrected the label to Pay.","created_at":"2026-12-01T19:31:38.091Z","id":"01M8SHEPFBERE1N70QJQZKMXNM"},{"author_kind":"reporter","author_name":"trial-user-1","body":"still says Pya","capture":1,"created_at":"2026-12-01T19:31:38.224Z","id":"01M8SHEPKGF58R5T79G0DWJJ8M"}],"created_at":"2026-12-01T19:31:18.586Z","fixes":[{"created_at":"2026-12-01T19:31:38.091Z","n":1,"outcome":"rejected","proposer_kind":"agent","proposer_name":"claude","summary":"Corrected the label to Pay.","url":"https://example.com/pr/1","verdict_at":"2026-12-01T19:31:38.224Z","verdict_note":"still says Pya"}],"has_clip":false,"id":"01M8SHE3DTCNEZHPE21S37RTVP","metadata":null,"metadata_version":1,"queue_id":"01M8SHD6P1QJEKCBZH1CMZBNVS","reopen_count":1,"reporter_id":"trial-user-1","server":{"received_at":"2026-12-01T19:31:18.583Z","version":"0.7.1"},"state":"open","status":"open"},{"anchor":{"custom_name":null,"file":"index.html","html_hash":null,"kind":"element","prefix":null,"quote":null,"rect":null,"selector":"#pay","suffix":null},"artifact":{"external_id":"http://localhost:5199/checkout","id":"v5dn6v30f68g","metadata":null,"metadata_version":1,"revision":null,"title":"Checkout","url":"http://localhost:5199/checkout"},"claim":null,"comments":[{"author_kind":"reporter","author_name":"trial-user-1","body":"The Pay button label reads 'Pya' instead of 'Pay'.","created_at":"2026-12-01T19:31:38.263Z","id":"01M8SHEPMQCQSTAQ65YC7NGDBS"}],"created_at":"2026-12-01T19:31:38.263Z","has_clip":false,"id":"01M8SHEPMQCQSTAQ65YC7NGDBR","metadata":null,"metadata_version":1,"queue_id":"01M8SHD6P1QJEKCBZH1CMZBNVS","reporter_id":"trial-user-1","server":{"received_at":"2026-12-01T19:31:38.262Z","version":"0.7.1"},"state":"open","status":"open"},{"anchor":{"custom_name":null,"file":"index.html","html_hash":null,"kind":"element","prefix":null,"quote":null,"rect":null,"selector":"#pay","suffix":null},"artifact":{"external_id":"http://localhost:5199/checkout","id":"v5dn6v30f68g","metadata":null,"metadata_version":1,"revision":null,"title":"Checkout","url":"http://localhost:5199/checkout"},"claim":null,"comments":[{"author_kind":"reporter","author_name":"trial-user-1","body":"The Pay button label reads 'Pya' instead of 'Pay'.","created_at":"2026-12-01T19:31:49.984Z","id":"01M8SHF230KFA46HCGYS2XR2J9"}],"created_at":"2026-12-01T19:31:49.984Z","has_clip":false,"id":"01M8SHF230KFA46HCGYS2XR2J8","metadata":null,"metadata_version":1,"queue_id":"01M8SHD6P1QJEKCBZH1CMZBNVS","reporter_id":"trial-user-1","server":{"received_at":"2026-12-01T19:31:49.984Z","version":"0.7.1"},"state":"open","status":"open"}]}"##;

    #[test]
    fn work_takes_a_pages_reports_in_the_order_they_arrived() {
        let page: Value = serde_json::from_str(OPEN_PAGE).unwrap();
        assert_eq!(
            report_ids(&page),
            [
                "01M8SHE3DTCNEZHPE21S37RTVP",
                "01M8SHEPMQCQSTAQ65YC7NGDBR",
                "01M8SHF230KFA46HCGYS2XR2J8"
            ]
        );
        assert!(page["next"].is_null());
        assert!(report_ids(&json!({"reports": []})).is_empty());
        assert!(report_ids(&json!({})).is_empty());
    }

    #[test]
    fn a_programs_fix_becomes_the_fix_routes_body() {
        // The body the fix route took in the same run: a summary and a URL.
        let (reply, o) = outcome(
            true,
            r#"{"reply": "Looking at the Pay label now.",
                "fix": {"summary": "Corrected the label to Pay.", "url": "https://example.com/pr/1", "extra": 1}}"#,
        );
        assert_eq!(reply.as_deref(), Some("Looking at the Pay label now."));
        assert_eq!(
            o,
            Outcome::Fix(
                json!({"summary": "Corrected the label to Pay.", "url": "https://example.com/pr/1"})
            )
        );
        let (reply, o) = outcome(true, r#"{"fix": {"summary": "s", "commit": null}}"#);
        assert_eq!(reply, None);
        assert_eq!(o, Outcome::Fix(json!({"summary": "s"})));
    }

    #[test]
    fn a_programs_resolve_names_a_reason_the_queue_takes() {
        assert_eq!(
            outcome(true, r#"{"resolve": {"reason": "duplicate"}}"#).1,
            Outcome::Resolve(json!({"reason": "duplicate"}))
        );
        assert_eq!(
            outcome(true, r#"{"resolve": {}}"#).1,
            Outcome::Resolve(json!({}))
        );
        assert!(matches!(
            outcome(true, r#"{"resolve": {"reason": "bored"}}"#).1,
            Outcome::Release(_)
        ));
    }

    #[test]
    fn any_other_answer_releases_the_claim_and_posts_nothing() {
        for (ok, stdout) in [
            (false, r#"{"fix": {"summary": "s"}}"#),
            (true, ""),
            (true, "done"),
            (true, "[]"),
            (true, "{}"),
            (true, r#"{"reply": "hello"}"#),
            (true, r#"{"fix": {"summary": "  "}}"#),
            (true, r#"{"fix": {"summary": "s", "url": 3}}"#),
            (true, r#"{"fix": {"summary": "s"}, "resolve": {}}"#),
        ] {
            let (reply, o) = outcome(ok, stdout);
            assert!(matches!(o, Outcome::Release(_)), "{stdout}");
            assert_eq!(reply, None, "{stdout}");
        }
    }

    #[test]
    fn work_prints_a_reports_line_with_what_happened() {
        assert_eq!(
            work_line("fix_proposed", "q1", "t1", &json!({})),
            json!({"event": "fix_proposed", "queue": "q1", "report_id": "t1"})
        );
        assert_eq!(
            work_line("skipped", "q1", "t1", &json!({"code": "claim_required"})),
            json!({"event": "skipped", "queue": "q1", "report_id": "t1", "code": "claim_required"})
        );
    }

    #[test]
    fn release_of_names_the_version_then_the_id_then_the_commit() {
        assert_eq!(release_of(&json!({"version": "0.6.1", "id": "r"})), "0.6.1");
        assert_eq!(release_of(&json!({"id": "r9"})), "r9");
        assert_eq!(
            release_of(&json!({"commit": "0123456789abcdef"})),
            "0123456789ab"
        );
        assert_eq!(release_of(&Value::Null), "-");
    }
}
