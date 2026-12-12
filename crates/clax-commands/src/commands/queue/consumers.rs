//! `clax queue consumer add|ls|rm|mode` and `clax queue send`: a queue's
//! consumers, which its admins keep, and the report a person sends to one.

use super::{QueueArg, cell, check_id, print_json, print_table, queue_id};
use crate::client::Client;
use crate::term;
use anyhow::{Context, anyhow, bail};
use serde_json::{Value, json};

/// The variables `consumer add --write-env` appends.
pub const ENV_NAMES: [&str; 2] = ["CLAX_URL", "CLAX_CONSUMER_TOKEN"];

#[derive(clap::Subcommand)]
pub enum ConsumerCmd {
    /// Add a consumer to the queue (you are its admin). Its token is shown
    /// once.
    ///
    /// A consumer is offered the reports sent to it; with --auto, also the
    /// reports sent to no consumer. --write-env appends CLAX_URL and
    /// CLAX_CONSUMER_TOKEN to a file instead of printing them.
    Add(AddArgs),
    /// List the queue's consumers: `ID  NAME  MODE`.
    Ls(LsArgs),
    /// Remove a consumer: its token stops working, and the reports sent to
    /// it are sent to no consumer.
    Rm(NameArgs),
    /// Set a consumer's mode: `auto` (also offered reports sent to no
    /// consumer) or `manual`.
    Mode(ModeArgs),
}

#[derive(clap::Args)]
pub struct AddArgs {
    /// Its name: letters, digits, `.`, `_` or `-` (at most 60).
    pub name: String,
    #[command(flatten)]
    pub queue: QueueArg,
    /// Also offer it every report sent to no consumer.
    #[arg(long)]
    pub auto: bool,
    /// An env file to append CLAX_URL and CLAX_CONSUMER_TOKEN to (made,
    /// owner-only, if missing) instead of printing them.
    #[arg(long, value_name = "PATH")]
    pub write_env: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
pub struct LsArgs {
    #[command(flatten)]
    pub queue: QueueArg,
}

#[derive(clap::Args)]
pub struct NameArgs {
    /// The consumer's name or ID.
    pub consumer: String,
    #[command(flatten)]
    pub queue: QueueArg,
}

#[derive(clap::Args)]
pub struct ModeArgs {
    /// The consumer's name or ID.
    pub consumer: String,
    /// `auto` or `manual`.
    #[arg(value_enum)]
    pub mode: ModeArg,
    #[command(flatten)]
    pub queue: QueueArg,
}

/// A consumer's mode, as `consumer mode` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ModeArg {
    Auto,
    Manual,
}

impl ModeArg {
    fn wire(self) -> &'static str {
        match self {
            ModeArg::Auto => "auto",
            ModeArg::Manual => "manual",
        }
    }
}

#[derive(clap::Args)]
pub struct SendArgs {
    /// The report's ID.
    pub report: String,
    #[command(flatten)]
    pub queue: QueueArg,
    /// The consumer to send it to, by name or ID.
    #[arg(long, value_name = "CONSUMER", required_unless_present = "nobody")]
    pub to: Option<String>,
    /// Send it to no consumer.
    #[arg(long, conflicts_with = "to")]
    pub nobody: bool,
}

/// Queue `qid`'s consumers, as `GET /api/queues/<qid>/consumers` lists them.
pub(super) fn list(
    call: impl Fn(&str) -> anyhow::Result<Value>,
    qid: &str,
) -> anyhow::Result<Vec<Value>> {
    let v = call(&format!("/api/queues/{qid}/consumers"))?;
    Ok(v["consumers"].as_array().cloned().unwrap_or_default())
}

/// The consumer among `all` that `named` names (its name or ID); without
/// one, the only consumer. An error naming the choices otherwise.
pub(super) fn pick<'a>(all: &'a [Value], named: Option<&str>) -> anyhow::Result<&'a Value> {
    let names = || {
        all.iter()
            .map(|k| term::clean_line(k["name"].as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match named {
        Some(n) => all
            .iter()
            .find(|k| k["name"] == n || k["id"] == n)
            .ok_or_else(|| match all.len() {
                0 => anyhow!("the queue has no consumer named {}", term::clean_line(n)),
                _ => anyhow!(
                    "the queue has no consumer named {}: its consumers are {}",
                    term::clean_line(n),
                    names()
                ),
            }),
        None => match all {
            [only] => Ok(only),
            [] => bail!(
                "the queue has no consumer: an admin adds one with `clax queue consumer add <name>`"
            ),
            _ => bail!("the queue has consumers {}: name one with --as", names()),
        },
    }
}

fn consumer_id(c: &Client, qid: &str, named: &str) -> anyhow::Result<(String, String)> {
    let all = list(|p| c.get(p), qid)?;
    let k = pick(&all, Some(named))?;
    Ok((
        k["id"].as_str().unwrap_or_default().to_string(),
        k["name"].as_str().unwrap_or_default().to_string(),
    ))
}

pub fn run(cli: &crate::Cli, c: &Client, cmd: &ConsumerCmd) -> anyhow::Result<()> {
    match cmd {
        ConsumerCmd::Add(a) => add(cli, c, a),
        ConsumerCmd::Ls(a) => {
            let qid = queue_id(&a.queue)?;
            let all = list(|p| c.get(p), &qid)?;
            if cli.json {
                return print_json(&json!({"queue": qid, "consumers": all}));
            }
            if all.is_empty() {
                println!("No consumers.");
                return Ok(());
            }
            let rows: Vec<Vec<String>> = all
                .iter()
                .map(|k| vec![cell(&k["id"]), cell(&k["name"]), cell(&k["mode"])])
                .collect();
            print_table(&["ID", "NAME", "MODE"], &rows);
            Ok(())
        }
        ConsumerCmd::Rm(a) => {
            let qid = queue_id(&a.queue)?;
            let (kid, name) = consumer_id(c, &qid, &a.consumer)?;
            c.delete(&format!("/api/queues/{qid}/consumers/{kid}"))?;
            if cli.json {
                return print_json(&json!({"queue": qid, "removed": kid}));
            }
            println!("removed consumer {}", term::clean_line(&name));
            Ok(())
        }
        ConsumerCmd::Mode(a) => {
            let qid = queue_id(&a.queue)?;
            let (kid, name) = consumer_id(c, &qid, &a.consumer)?;
            let v = c.patch(
                &format!("/api/queues/{qid}/consumers/{kid}"),
                &json!({"mode": a.mode.wire()}),
            )?;
            if cli.json {
                return print_json(&v);
            }
            println!("consumer {} is {}", term::clean_line(&name), a.mode.wire());
            Ok(())
        }
    }
}

fn add(cli: &crate::Cli, c: &Client, a: &AddArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    let env = match &a.write_env {
        Some(p) => {
            let p = std::path::absolute(p)?;
            clax_mcp::tools::open_env_file(&p)
                .with_context(|| format!("cannot append to {}", p.display()))?;
            Some(p)
        }
        None => None,
    };
    let mode = if a.auto { "auto" } else { "manual" };
    let v = c.post(
        &format!("/api/queues/{qid}/consumers"),
        &json!({"name": a.name, "mode": mode}),
    )?;
    let token = v["token"].as_str().unwrap_or_default();
    let url = c.browser_url("");
    let [u, t] = ENV_NAMES;
    if let Some(p) = &env {
        clax_mcp::tools::append_env_lines(p, &[(u, &url), (t, token)])
            .with_context(|| format!("cannot append to {}", p.display()))?;
    }
    if cli.json {
        let mut out = json!({"consumer": v["consumer"]});
        match &env {
            Some(p) => out["wrote"] = json!(p.to_string_lossy()),
            None => out["token"] = json!(token),
        }
        return print_json(&out);
    }
    println!(
        "added consumer {} ({mode})",
        term::clean_line(v["consumer"]["name"].as_str().unwrap_or(&a.name))
    );
    match &env {
        Some(p) => println!("wrote {u} and {t} to {}", p.display()),
        None => {
            println!("its token, shown this once (keep it in the consumer's secrets):");
            println!("{u}={}", term::clean_line(&url));
            println!("{t}={}", term::clean_line(token));
        }
    }
    Ok(())
}

pub fn send(cli: &crate::Cli, c: &Client, a: &SendArgs) -> anyhow::Result<()> {
    let qid = queue_id(&a.queue)?;
    check_id(&a.report, "report")?;
    let to = match &a.to {
        Some(n) => Some(consumer_id(c, &qid, n)?),
        None => None,
    };
    let v = c.post(
        &format!("/api/queues/{qid}/reports/{}/send", a.report),
        &json!({"consumer": to.as_ref().map(|(id, _)| id)}),
    )?;
    if cli.json {
        return print_json(&v);
    }
    let tid = term::clean_line(&a.report);
    match to {
        Some((_, name)) => println!("sent {tid} to {}", term::clean_line(&name)),
        None => println!("sent {tid} to no consumer"),
    }
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_consumer_is_named_or_the_only_one() {
        let one = vec![json!({"id": "K1", "name": "ci"})];
        assert_eq!(pick(&one, None).unwrap()["id"], "K1");
        assert_eq!(pick(&one, Some("K1")).unwrap()["name"], "ci");
        let two = vec![
            json!({"id": "K1", "name": "ci"}),
            json!({"id": "K2", "name": "laptop"}),
        ];
        assert_eq!(pick(&two, Some("laptop")).unwrap()["id"], "K2");
        let e = pick(&two, None).unwrap_err().to_string();
        assert!(e.contains("ci, laptop") && e.contains("--as"), "{e}");
        let e = pick(&two, Some("nope")).unwrap_err().to_string();
        assert!(e.contains("ci, laptop"), "{e}");
        let e = pick(&[], None).unwrap_err().to_string();
        assert!(e.contains("clax queue consumer add"), "{e}");
    }
}
