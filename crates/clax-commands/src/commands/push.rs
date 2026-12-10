//! `clax push <artifact> [--to <remote>]`: publishes a local artifact to a
//! public Clax (`clax remote add`), every version it has not had there, in
//! order; later pushes send the new ones. When the public copy has
//! versions this Clax did not push, the push is refused: `--fork` pushes
//! onto a fork of it, `--new` as a new public artifact.

use crate::client::Client;
use clax_core::Home;
use serde_json::{Value, json};

#[derive(clap::Args)]
pub struct Args {
    /// The artifact (ID or URL).
    pub target: String,
    /// The public Clax (name or origin); the only one when there is one.
    #[arg(long)]
    pub to: Option<String>,
    /// Push every version as a new public artifact.
    #[arg(long, conflicts_with = "fork")]
    pub new: bool,
    /// Push onto a fork of the public copy, from the version pushed last.
    #[arg(long)]
    pub fork: bool,
    /// Let agents push this artifact's new versions without asking you.
    #[arg(long, conflicts_with = "no_follow")]
    pub follow: bool,
    /// Make agents ask you again before each push of this artifact.
    #[arg(long)]
    pub no_follow: bool,
}

pub fn run(cli: &crate::Cli, home: &Home, a: &Args) -> anyhow::Result<()> {
    let id = super::open::id_from(&a.target)?;
    let c = Client::connect(home, cli.port_for(home)?)?;
    let mode = if a.new {
        "new"
    } else if a.fork {
        "fork"
    } else {
        "update"
    };
    let auto = if a.follow {
        Some(true)
    } else if a.no_follow {
        Some(false)
    } else {
        None
    };
    let v = c.post(
        &format!("/api/artifacts/{id}/push"),
        &json!({"remote": a.to, "mode": mode, "auto": auto}),
    )?;
    super::print(cli, v, format_push);
    Ok(())
}

fn thread_diff_summary(ls: &Value) -> Option<String> {
    if !ls.is_object() {
        return None;
    }
    let state = ls["state"].as_str().unwrap_or("in_sync");
    let threads_ahead = ls["threads_ahead"].as_u64().unwrap_or(0);
    let threads_behind = ls["threads_behind"].as_u64().unwrap_or(0);
    let pending = ls["pending"].as_u64().unwrap_or(0);
    let failed = ls["failed"].as_u64().unwrap_or(0);
    let failed_q = ls["failed_questions"].as_u64().unwrap_or(0);
    let unreachable = ls["unreachable_since"].as_str();
    let read_error = ls["read_error"].as_str();
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(format!(
            "{failed} thread write{} failed (retry in browser)",
            if failed == 1 { "" } else { "s" }
        ));
    } else if threads_ahead > 0 && threads_behind > 0 {
        parts.push(format!(
            "diverged ({threads_ahead} thread{} ahead, {threads_behind} behind)",
            if threads_ahead == 1 { "" } else { "s" }
        ));
    } else if threads_ahead > 0 {
        if pending > 0 {
            parts.push(format!("threads ahead ({pending} pending)"));
        } else {
            parts.push(format!(
                "{threads_ahead} thread{} ahead",
                if threads_ahead == 1 { "" } else { "s" }
            ));
        }
    } else if threads_behind > 0 {
        parts.push(format!(
            "{threads_behind} thread{} behind",
            if threads_behind == 1 { "" } else { "s" }
        ));
    } else if state != "in_sync" {
        parts.push(state.replace('_', " "));
    }
    if failed_q > 0 {
        parts.push(format!(
            "{failed_q} question{} failed",
            if failed_q == 1 { "" } else { "s" }
        ));
    }
    if let Some(since) = unreachable {
        parts.push(format!("remote unreachable since {since}"));
    }
    if let Some(err) = read_error {
        parts.push(format!("read error: {err}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("; "))
    }
}

fn format_push(j: &Value) -> String {
    let n = j["pushed"].as_array().map(Vec::len).unwrap_or(0);
    let url = j["url"].as_str().unwrap_or_default();
    let diff = thread_diff_summary(&j["link_state"]);
    let mut out = match n {
        0 => match diff {
            Some(ref d) => format!("versions up to date; {d}: {url}"),
            None => format!("up to date: {url}"),
        },
        1 => format!("pushed 1 version: {url}"),
        n => format!("pushed {n} versions: {url}"),
    };
    if n > 0
        && let Some(d) = diff
    {
        out.push_str(&format!("\n{d}"));
    }
    if let Some(k) = j["assets_not_pushed"].as_u64().filter(|k| *k > 0) {
        out.push_str(&format!(
            "\n{k} asset{} that no pushed version references stayed on this machine",
            if k == 1 { "" } else { "s" },
        ));
    }
    out
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn format_push_reports_thread_differences_honestly() {
        let url = "https://clax.dev/a/p1";
        assert_eq!(
            format_push(&json!({
                "url": url,
                "pushed": [],
                "assets_not_pushed": 0,
                "link_state": {
                    "state": "in_sync",
                    "threads_ahead": 0, "threads_behind": 0,
                    "pending": 0, "failed": 0, "failed_questions": 0,
                    "unreachable_since": null, "read_error": null
                }
            })),
            format!("up to date: {url}")
        );
        assert_eq!(
            format_push(&json!({
                "url": url,
                "pushed": [],
                "link_state": {
                    "state": "ahead",
                    "threads_ahead": 1, "threads_behind": 0,
                    "pending": 2, "failed": 0, "failed_questions": 0,
                    "unreachable_since": null, "read_error": null
                }
            })),
            format!("versions up to date; threads ahead (2 pending): {url}")
        );
        assert_eq!(
            format_push(&json!({
                "url": url,
                "pushed": [],
                "link_state": {
                    "state": "diverged",
                    "threads_ahead": 1, "threads_behind": 2,
                    "pending": 1, "failed": 0, "failed_questions": 0,
                    "unreachable_since": null, "read_error": null
                }
            })),
            format!("versions up to date; diverged (1 thread ahead, 2 behind): {url}")
        );
        assert_eq!(
            format_push(&json!({
                "url": url,
                "pushed": [],
                "link_state": {
                    "state": "ahead",
                    "threads_ahead": 1, "threads_behind": 0,
                    "pending": 0, "failed": 1, "failed_questions": 0,
                    "unreachable_since": null, "read_error": null
                }
            })),
            format!("versions up to date; 1 thread write failed (retry in browser): {url}")
        );
        let pushed_with_threads = format_push(&json!({
            "url": url,
            "pushed": [{"n": 2, "remote_n": 2}],
            "link_state": {
                "state": "behind",
                "threads_ahead": 0, "threads_behind": 2,
                "pending": 0, "failed": 0, "failed_questions": 0,
                "unreachable_since": null, "read_error": null
            }
        }));
        assert_eq!(
            pushed_with_threads,
            format!("pushed 1 version: {url}\n2 threads behind")
        );
    }
}
