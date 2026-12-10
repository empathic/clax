//! `clax content`: where this home keeps its artifacts' versions
//! (`clax_store::native_content`), and the removal of the old version files
//! of artifacts whose versions moved into git
//! (`clax_store::content_move`).

use clax_core::{ArtifactId, Home};
use clax_store::Store;
use serde_json::json;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Show how many artifacts keep their versions in git and how many in
    /// files, and each artifact whose move into git failed, with why (the
    /// default).
    Status,
    /// Remove the old version files (artifacts/<id>/versions/) of every
    /// artifact whose versions moved into git, after checking each file
    /// against git again; an artifact whose old files differ keeps them and
    /// is named. Clax never removes them on its own.
    Cleanup(CleanupArgs),
}

#[derive(clap::Args)]
pub struct CleanupArgs {
    /// List what would be removed, removing nothing.
    #[arg(long)]
    dry_run: bool,
}

fn status(cli: &crate::Cli, store: &Store) -> anyhow::Result<()> {
    let native = store
        .native_content()
        .ok_or_else(|| anyhow::anyhow!("this home's content is not kept in its files"))?;
    let (mut git, mut files) = (Vec::new(), Vec::new());
    for a in store.list_artifacts()? {
        let Ok(id) = ArtifactId::parse(&a.id) else {
            continue;
        };
        match native.place(&id)? {
            clax_store::native_content::Place::Git => git.push(a.id),
            clax_store::native_content::Place::Files => files.push(a.id),
        }
    }
    let failed: Vec<serde_json::Value> = store
        .content_moves()?
        .into_iter()
        .filter_map(|m| {
            let why = m.failure?;
            Some(json!({"artifact": m.artifact_id, "tried_at": m.tried_at, "failure": why}))
        })
        .collect();
    let new_in = if native.new_in_git() { "git" } else { "files" };
    let out = json!({
        "in_git": git,
        "in_files": files,
        "new_artifacts_in": new_in,
        "failed": failed,
    });
    super::print(cli, out, |v| {
        let mut lines = vec![format!(
            "{} artifacts in git, {} in files; new artifacts in {new_in}",
            v["in_git"].as_array().map_or(0, Vec::len),
            v["in_files"].as_array().map_or(0, Vec::len),
        )];
        for f in v["failed"].as_array().into_iter().flatten() {
            lines.push(format!(
                "{} stays in files: {}",
                f["artifact"].as_str().unwrap_or(""),
                f["failure"].as_str().unwrap_or("")
            ));
        }
        lines.join("\n")
    });
    Ok(())
}

fn cleanup(cli: &crate::Cli, home: &Home, store: &Store, dry_run: bool) -> anyhow::Result<()> {
    let done = store.cleanup_moved_content(dry_run)?;
    let rel = |p: &std::path::Path| {
        p.strip_prefix(home.root())
            .unwrap_or(p)
            .display()
            .to_string()
    };
    let out = json!({
        "dry_run": dry_run,
        "removed": done.removed.iter().map(|p| rel(p)).collect::<Vec<_>>(),
        "kept": done.kept.iter().map(|(id, why)| json!({"artifact": id, "why": why})).collect::<Vec<_>>(),
    });
    super::print(cli, out, |v| {
        let verb = if dry_run { "would remove" } else { "removed" };
        let mut lines: Vec<String> = v["removed"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| format!("{verb} {}", p.as_str().unwrap_or("")))
            .collect();
        for k in v["kept"].as_array().into_iter().flatten() {
            lines.push(format!(
                "kept {}: {}",
                k["artifact"].as_str().unwrap_or(""),
                k["why"].as_str().unwrap_or("")
            ));
        }
        if lines.is_empty() {
            lines.push("no old version files to remove".into());
        }
        lines.join("\n")
    });
    if done.kept.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("some artifacts kept their old version files")
    }
}

pub fn run(cli: &crate::Cli, home: &Home, cmd: Option<&Cmd>) -> anyhow::Result<()> {
    let store = Store::open(home)?;
    match cmd {
        None | Some(Cmd::Status) => status(cli, &store),
        Some(Cmd::Cleanup(a)) => cleanup(cli, home, &store, a.dry_run),
    }
}
