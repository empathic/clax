use crate::client::Client;
use clax_core::Home;
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct Args {
    /// Show the current version's files for this artifact instead.
    #[arg(long)]
    pub files: Option<String>,
    /// Only artifacts carrying this tag (name or ID). Repeatable: every tag
    /// named.
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Only artifacts published from this directory or its git repository
    /// (including linked worktrees).
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Only artifacts published from the current project (current working
    /// directory or its git repository, including linked worktrees).
    #[arg(long, conflicts_with = "dir")]
    pub project: bool,
}

pub fn run(cli: &crate::Cli, home: &Home, a: &Args) -> anyhow::Result<()> {
    let c = Client::connect(home, cli.port_for(home)?)?;
    if let Some(target) = &a.files {
        let id = super::open::id_from(target)?;
        let res = c.get(&format!("/api/artifacts/{id}/files"))?;
        super::print(cli, res, |j| {
            j["files"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{:>8}  {:<24} {}",
                        v["size"],
                        v["content_type"].as_str().unwrap_or(""),
                        k
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        });
        return Ok(());
    }
    let dir_filter = if a.project {
        let cwd = std::env::current_dir()?;
        Some(clax_core::names::project_root(&cwd))
    } else if let Some(d) = &a.dir {
        let abs = if d.is_absolute() {
            d.clone()
        } else {
            std::env::current_dir()?.join(d)
        };
        Some(clax_core::names::project_root(&abs))
    } else {
        None
    };
    let path = if a.tags.is_empty() && dir_filter.is_none() {
        "/api/artifacts".to_string()
    } else {
        let mut params: Vec<(&str, &str)> = a.tags.iter().map(|t| ("tag", t.as_str())).collect();
        if let Some(d) = &dir_filter {
            params.push(("dir", d.as_str()));
        }
        let url = reqwest::Url::parse_with_params("http://clax/api/artifacts", params)?;
        format!("/api/artifacts?{}", url.query().unwrap_or_default())
    };
    let res = c.get(&path)?;
    super::print(cli, res, |j| {
        let mut lines = vec![format!(
            "{:<12}  {:>3}  {:<6}  {:<24}  {}",
            "ID", "V", "PINNED", "UPDATED", "TITLE"
        )];
        for a in j["artifacts"].as_array().unwrap() {
            let tags = super::tags::names(&a["tags"]);
            lines.push(format!(
                "{:<12}  {:>3}  {:<6}  {:<24}  {}{}",
                a["id"].as_str().unwrap(),
                a["current_version"],
                if a["pinned"].as_bool().unwrap_or(false) {
                    "yes"
                } else {
                    ""
                },
                a["updated_at"].as_str().unwrap_or(""),
                a["title"].as_str().unwrap_or(""),
                if tags.is_empty() {
                    String::new()
                } else {
                    format!("  [{tags}]")
                }
            ));
        }
        lines.join("\n")
    });
    Ok(())
}
