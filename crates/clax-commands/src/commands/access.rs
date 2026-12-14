//! `clax access`: the grants of this machine's daemon, what stands and
//! ending one.

use crate::client::Client;
use clap::Subcommand;
use clax_core::Home;

#[derive(Subcommand)]
pub enum Cmd {
    /// List every live grant: who gave what to whom, and until when.
    List,
    /// End a grant by its ID (as `clax access list` shows it). What it
    /// gave is gone at once: a browser whose grant it was is signed out.
    Revoke {
        /// The grant's ID.
        id: String,
    },
}

/// Runs `clax access`.
pub fn run(cli: &crate::Cli, home: &Home, cmd: &Cmd) -> anyhow::Result<()> {
    let c = Client::connect(home, cli.port_for(home)?)?;
    match cmd {
        Cmd::List => {
            let v = c.get("/api/access/grants")?;
            super::print(cli, v.clone(), |_| {
                let grants = v["grants"].as_array().cloned().unwrap_or_default();
                if grants.is_empty() {
                    return "no grants".to_string();
                }
                grants
                    .iter()
                    .map(|g| {
                        let text = |k: &str| g[k].as_str().unwrap_or("").to_string();
                        let access = match &g["access"] {
                            serde_json::Value::String(s) if s == "*" => "everything".to_string(),
                            other => other.to_string(),
                        };
                        let until = match g["expires_at"].as_str() {
                            Some(at) => format!(", until {at}"),
                            None => String::new(),
                        };
                        format!(
                            "{}  {} -> {}: {access} ({}{until})",
                            text("id"),
                            text("granter"),
                            text("receiver"),
                            text("event"),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        }
        Cmd::Revoke { id } => {
            let v = c.delete_json(&format!("/api/access/grants/{id}"))?;
            super::print(cli, v, |_| format!("revoked {id}"));
        }
    }
    Ok(())
}
