use crate::client::Client;
use crate::term::{self, Paint};
use clax_core::Home;
use serde_json::{Value, json};

#[derive(clap::Args)]
pub struct Args {
    /// Show sync status (versions and threads) for a specific artifact (ID or URL).
    pub target: Option<String>,
    /// Start a daemon if none is running.
    #[arg(long)]
    pub start: bool,
}

pub fn run(cli: &crate::Cli, home: &Home, a: &Args) -> anyhow::Result<()> {
    if let Some(target) = &a.target {
        return run_artifact(cli, home, target);
    }
    // Connected to another machine's Clax: the connection, as `clax
    // connect --status` shows it, and the person's agents there.
    if let Some((remote, agents)) = super::connect::remote_status(home, true)? {
        return {
            super::print(
                cli,
                json!({"running": false, "remote": remote, "agents": agents}),
                |j| {
                    let mut lines = super::connect::status_lines(&j["remote"]);
                    let agents = j["agents"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    if agents.is_empty() {
                        lines.push("none of your agents is running there".into());
                    } else {
                        lines.push("your agents there:".into());
                        lines.extend(agents.iter().map(super::people::agent_line));
                    }
                    lines.join("\n")
                },
            );
            Ok(())
        };
    }
    let c = if a.start {
        Some(Client::connect(home, cli.port_for(home)?)?)
    } else {
        Client::discover(home)
    };
    match c {
        Some(c) => {
            let mut out = super::daemon_json(&c);
            let hold = crate::client::upgrade_hold_for(home, &c.info.version);
            if let Some(h) = &hold {
                out["upgrade_held"] = h.to_json(home);
            }
            out["working"] = json!(working(&c));
            if let Some(b) = browser_signed_in(&c) {
                out["browser_signed_in"] = json!(b);
            }
            super::print(cli, out, |j| {
                let mut text = format!(
                    "running at {} (pid {}, v{}, commit {})",
                    j["url"].as_str().unwrap(),
                    j["pid"],
                    j["version"].as_str().unwrap(),
                    j["commit"]
                        .as_str()
                        .map_or("unknown", |c| c.get(..7).unwrap_or(c))
                );
                if j["browser_signed_in"] == false {
                    text.push_str("\nno browser is signed in: `clax open` signs yours in");
                }
                if let Some(h) = &hold {
                    text.push_str(&format!(
                        "\nupgrade held: {}\nwhy: {}",
                        h.line(home, &c.info.version),
                        h.reason
                    ));
                }
                let roster = j["working"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if roster.is_empty() {
                    text.push_str("\nno agent is working on an artifact");
                } else {
                    text.push_str("\nworking now:");
                    let paint = Paint::stdout();
                    for w in roster {
                        text.push_str(&format!("\n{}", roster_line(w, paint)));
                    }
                }
                text
            })
        }
        None => match clax_core::daemon::read_starting_info(home)
            .filter(|s| clax_core::daemon::pid_alive(s.pid))
        {
            // A daemon that has not answered yet: say what it is doing (a
            // first start may record the audit backfill for a while).
            Some(s) => super::print(
                cli,
                json!({"running": false, "starting": s, "home": home.root()}),
                |_| format!("starting: {}", s.line()),
            ),
            None => super::print(
                cli,
                serde_json::json!({"running": false, "home": home.root()}),
                |_| format!("not running (home {})", home.root().display()),
            ),
        },
    }
    // A config.toml that would stop the next start is named here, where a
    // person looking into "not running" will see it.
    if let Err(e) = cli.port_for(home) {
        eprintln!("error: {e}");
    }
    Ok(())
}

/// Whether any browser is signed in to the daemon as the owner's
/// (`GET /api/browser-login`); `None` when it cannot say, as a hosted
/// daemon, or one from before the route, cannot.
fn browser_signed_in(c: &Client) -> Option<bool> {
    c.get("/api/browser-login").ok()?["signed_in"].as_bool()
}

/// The working roster: each agent working on an artifact now, newest first,
/// as `{agent, harness, session_id, artifact_id, title, url, thread_ids,
/// threads, message, started_at, for_s}`; `threads` holds each thread's
/// `<artifact>#<n>` (null for one not found). Empty when the daemon cannot
/// say.
fn working(c: &Client) -> Vec<Value> {
    let Ok(r) = c.get("/api/working") else {
        return Vec::new();
    };
    let records = r["working"].as_array().cloned().unwrap_or_default();
    if records.is_empty() {
        return Vec::new();
    }
    let titles: std::collections::HashMap<String, String> = c
        .get("/api/artifacts")
        .ok()
        .and_then(|v| v["artifacts"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|a| {
            Some((
                a["id"].as_str()?.to_string(),
                a["title"].as_str()?.to_string(),
            ))
        })
        .collect();
    let mut numbers: std::collections::HashMap<String, Vec<Value>> = Default::default();
    let now = chrono::Utc::now();
    records
        .iter()
        .map(|w| {
            let aid = w["artifact_id"].as_str().unwrap_or_default().to_string();
            let thread_ids = w["thread_ids"].as_array().cloned().unwrap_or_default();
            let all = if thread_ids.is_empty() {
                &Vec::new()
            } else {
                &*numbers
                    .entry(aid.clone())
                    .or_insert_with(|| super::comments::all_threads(c, &aid).unwrap_or_default())
            };
            let threads: Vec<Value> = thread_ids
                .iter()
                .map(|tid| {
                    all.iter()
                        .position(|t| &t["id"] == tid)
                        .map_or(Value::Null, |i| json!(format!("{aid}#{}", i + 1)))
                })
                .collect();
            let for_s = w["started_at"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds().max(0));
            json!({
                "agent": w["agent"],
                "harness": w["harness"],
                "session_id": w["session_id"],
                "artifact_id": aid,
                "title": titles.get(&aid),
                "url": c.browser_url(&format!("/a/{aid}")),
                "thread_ids": thread_ids,
                "threads": threads,
                "message": w["message"],
                "started_at": w["started_at"],
                "for_s": for_s,
            })
        })
        .collect()
}

fn roster_line(w: &Value, paint: Paint) -> String {
    let who = format!(
        "{} {}",
        term::snippet(w["harness"].as_str().unwrap_or("agent"), 20),
        paint.dim(&format!(
            "({})",
            term::snippet(w["agent"].as_str().unwrap_or("?"), 30)
        ))
    );
    let title = term::snippet(w["title"].as_str().unwrap_or("(untitled)"), 50);
    let mut line = format!(
        "  {} on {} {}",
        paint.magenta(&who),
        paint.bold(&title),
        paint.dim(w["artifact_id"].as_str().unwrap_or(""))
    );
    let refs: Vec<String> = w["threads"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(|r| format!("#{}", r.rsplit_once('#').map_or(r, |(_, n)| n)))
        .collect();
    if !refs.is_empty() {
        line.push_str(&format!(" {}", paint.cyan(&refs.join(", "))));
    }
    if let Some(m) = w["message"].as_str() {
        line.push_str(&format!(": {}", term::snippet(m, 100)));
    }
    line.push_str(&paint.dim(&format!(
        " · {} · session {}",
        w["for_s"].as_i64().map(term::span).unwrap_or_default(),
        w["session_id"].as_str().unwrap_or("?")
    )));
    line
}

fn run_artifact(cli: &crate::Cli, home: &Home, target: &str) -> anyhow::Result<()> {
    let id = super::open::id_from(target)?;
    let c = Client::connect(home, cli.port_for(home)?)?;
    let art = c.get(&format!("/api/artifacts/{id}"))?;
    let remotes = match c.get(&format!("/api/artifacts/{id}/remotes?refresh=true")) {
        Ok(v) => Some(v),
        Err(e)
            if e.downcast_ref::<crate::remote::Refused>()
                .is_some_and(|r| r.status == 404) =>
        {
            None
        }
        Err(e) => return Err(e),
    };
    let threads = super::comments::all_threads(&c, &id)?;
    let total = threads.len();
    let open = threads.iter().filter(|t| t["status"] == "open").count();
    let resolved = total - open;
    let links = remotes
        .as_ref()
        .and_then(|v| v["links"].as_array())
        .cloned()
        .unwrap_or_default();
    let unsent = remotes
        .as_ref()
        .and_then(|v| v["unsent"].as_array())
        .cloned()
        .unwrap_or_default();
    let out = json!({
        "artifact": {
            "id": id,
            "title": art["artifact"]["title"],
            "current_version": art["artifact"]["current_version"],
            "url": c.browser_url(&format!("/a/{id}")),
        },
        "threads": {
            "total": total,
            "open": open,
            "resolved": resolved,
        },
        "links": links,
        "unsent": unsent,
    });
    super::print(cli, out, format_artifact_status);
    Ok(())
}

fn link_state_label(state: &str) -> &'static str {
    match state {
        "in_sync" => "in sync",
        "ahead" => "ahead",
        "behind" => "behind",
        "diverged" => "diverged",
        _ => "unknown",
    }
}

fn format_artifact_status(j: &Value) -> String {
    let title = j["artifact"]["title"].as_str().unwrap_or("(untitled)");
    let id = j["artifact"]["id"].as_str().unwrap_or("");
    let ver = j["artifact"]["current_version"].as_u64().unwrap_or(0);
    let open = j["threads"]["open"].as_u64().unwrap_or(0);
    let resolved = j["threads"]["resolved"].as_u64().unwrap_or(0);
    let mut text = format!("{title} ({id}) · v{ver} · {open} open, {resolved} resolved");
    let links = j["links"].as_array().map(Vec::as_slice).unwrap_or_default();
    if links.is_empty() {
        text.push_str("\nnot linked to any public Clax");
    } else {
        for l in links {
            let name = l["remote_name"]
                .as_str()
                .or_else(|| l["origin"].as_str())
                .unwrap_or("remote");
            let state = l["state"].as_str().unwrap_or("in_sync");
            let va = l["versions_ahead"].as_u64().unwrap_or(0);
            let vb = l["versions_behind"].as_u64().unwrap_or(0);
            let ta = l["threads_ahead"].as_u64().unwrap_or(0);
            let tb = l["threads_behind"].as_u64().unwrap_or(0);
            let pushed_n = l["pushed_n"].as_u64().unwrap_or(0);
            let remote_n = l["remote_n"].as_u64().unwrap_or(0);
            let pending = l["pending"].as_u64().unwrap_or(0);
            let failed = l["failed"].as_u64().unwrap_or(0);
            let failed_q = l["failed_questions"].as_u64().unwrap_or(0);
            let mut parts = Vec::new();
            let v_part = match (va, vb) {
                (0, 0) => format!("versions: in sync (v{pushed_n})"),
                (a, 0) => format!("versions: {a} ahead (pushed v{pushed_n})"),
                (0, b) => format!("versions: {b} behind (remote past v{remote_n})"),
                (a, b) => {
                    format!(
                        "versions: {a} ahead, {b} behind (pushed v{pushed_n}, remote v{remote_n})"
                    )
                }
            };
            parts.push(v_part);
            let t_part = match (ta, tb) {
                (0, 0) => "threads: in sync".to_string(),
                (a, 0) => format!("threads: {a} ahead"),
                (0, b) => format!("threads: {b} behind"),
                (a, b) => format!("threads: {a} ahead, {b} behind"),
            };
            parts.push(t_part);
            if l["auto"] == true {
                parts.push("follow".into());
            }
            if l["download_only"] == true {
                parts.push("download only".into());
            }
            if pending > 0 {
                parts.push(format!("{pending} pending"));
            }
            if failed > 0 {
                parts.push(format!("{failed} failed"));
            }
            if failed_q > 0 {
                parts.push(format!(
                    "{failed_q} failed question{}",
                    if failed_q == 1 { "" } else { "s" }
                ));
            }
            if l["remote_status"].as_str() == Some("signed_out") {
                parts.push("signed out".into());
            }
            if let Some(since) = l["sync"]["unreachable_since"].as_str() {
                parts.push(format!("unreachable since {since}"));
            }
            if let Some(err) = l["read_error"].as_str() {
                parts.push(format!("read error: {err}"));
            }
            let url = l["url"].as_str().unwrap_or("");
            text.push_str(&format!(
                "\n  {name}: {} ({}) — {url}",
                link_state_label(state),
                parts.join("; ")
            ));
        }
    }
    let unsent = j["unsent"].as_array().map(Vec::len).unwrap_or(0);
    if unsent > 0 {
        text.push_str(&format!(
            "\n  {unsent} unsent thread write{} from an ended link",
            if unsent == 1 { "" } else { "s" }
        ));
    }
    text
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn format_artifact_status_renders_all_link_states_and_counts() {
        let doc = |link: Value| {
            json!({
                "artifact": {"id": "7q3k9mzx2b4t", "title": "Plan", "current_version": 3},
                "threads": {"total": 2, "open": 1, "resolved": 1},
                "links": [link],
                "unsent": []
            })
        };
        let in_sync = format_artifact_status(&doc(json!({
            "remote_name": "clax.dev",
            "url": "https://clax.dev/a/p1",
            "state": "in_sync",
            "pushed_n": 3, "remote_n": 3,
            "versions_ahead": 0, "versions_behind": 0,
            "threads_ahead": 0, "threads_behind": 0,
            "auto": true, "download_only": false,
            "pending": 0, "failed": 0, "failed_questions": 0,
            "sync": {"unreachable_since": null}, "read_error": null
        })));
        assert!(in_sync.contains("clax.dev: in sync"), "{in_sync}");
        assert!(in_sync.contains("versions: in sync (v3)"), "{in_sync}");
        assert!(in_sync.contains("threads: in sync"), "{in_sync}");
        assert!(in_sync.contains("follow"), "{in_sync}");

        let ahead = format_artifact_status(&doc(json!({
            "remote_name": "clax.dev",
            "url": "https://clax.dev/a/p1",
            "state": "ahead",
            "pushed_n": 2, "remote_n": 2,
            "versions_ahead": 1, "versions_behind": 0,
            "threads_ahead": 2, "threads_behind": 0,
            "auto": false, "download_only": true,
            "pending": 3, "failed": 0, "failed_questions": 0,
            "sync": {"unreachable_since": null}, "read_error": null
        })));
        assert!(ahead.contains("clax.dev: ahead"), "{ahead}");
        assert!(ahead.contains("versions: 1 ahead"), "{ahead}");
        assert!(ahead.contains("threads: 2 ahead"), "{ahead}");
        assert!(ahead.contains("download only"), "{ahead}");
        assert!(ahead.contains("3 pending"), "{ahead}");

        let behind = format_artifact_status(&doc(json!({
            "remote_name": "clax.dev",
            "url": "https://clax.dev/a/p1",
            "state": "behind",
            "pushed_n": 3, "remote_n": 3,
            "versions_ahead": 0, "versions_behind": 2,
            "threads_ahead": 0, "threads_behind": 1,
            "auto": false, "download_only": false,
            "pending": 0, "failed": 0, "failed_questions": 0,
            "sync": {"unreachable_since": null}, "read_error": null
        })));
        assert!(behind.contains("clax.dev: behind"), "{behind}");
        assert!(behind.contains("versions: 2 behind"), "{behind}");
        assert!(behind.contains("threads: 1 behind"), "{behind}");

        let diverged = format_artifact_status(&doc(json!({
            "remote_name": "clax.dev",
            "url": "https://clax.dev/a/p1",
            "state": "diverged",
            "pushed_n": 2, "remote_n": 2,
            "versions_ahead": 1, "versions_behind": 1,
            "threads_ahead": 1, "threads_behind": 2,
            "auto": false, "download_only": false,
            "pending": 0, "failed": 1, "failed_questions": 0,
            "sync": {"unreachable_since": "2026-10-15T10:00:00Z"},
            "read_error": "thread too large"
        })));
        assert!(diverged.contains("clax.dev: diverged"), "{diverged}");
        assert!(
            diverged.contains("versions: 1 ahead, 1 behind"),
            "{diverged}"
        );
        assert!(
            diverged.contains("threads: 1 ahead, 2 behind"),
            "{diverged}"
        );
        assert!(diverged.contains("1 failed"), "{diverged}");
        assert!(diverged.contains("unreachable since"), "{diverged}");
        assert!(
            diverged.contains("read error: thread too large"),
            "{diverged}"
        );
    }
}
