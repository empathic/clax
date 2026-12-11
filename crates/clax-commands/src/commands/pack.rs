//! `clax pack`: what the author of a clax's packs checks them with (the
//! Pack API reference, `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`).
//! `check` reads a clax's directory and runs the static checks of the
//! reference's section 11 over its `clax.json` and its `packs/`.
//!
//! `check` reads the files of one directory and writes text. It does not
//! read or make the Clax home, start or reach a daemon, or use the
//! network.

use clax_pack::{Disk, Place, Refusal, Report, SPOKEN, Settings};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Check the packs of a clax, as a publish checks them.
    ///
    /// DIR is the clax's directory, the one that holds its `clax.json`
    /// (default: the current directory). Its `clax.json` (at most 16 MiB,
    /// as a publish takes any file)
    /// and every file under its `packs/` are read; nothing else of it is,
    /// and no file further than one byte over its size limit. A symbolic
    /// link or any other file that is not a regular file under `packs/`
    /// is refused as `unexpected_file`, and not followed, and its pack
    /// has no hash. A file that is not UTF-8 is read as it is, and
    /// refused as `not_text`. A directory that holds no file is not part
    /// of a clax's packs.
    ///
    /// Each refusal is a line on stderr: `error: <path>: <code>:
    /// <message>`, with `:<line>` after the path for a line of the file
    /// or `#<JSON Pointer>` for a value of it; the path is from the clax's
    /// directory. At most 64 are said, one for each file, in the
    /// reference's order; a last line then says how many more files have
    /// one. Stdout has a line `<pack> sha256:<hash>` for each pack that
    /// passed every check, then `Pack API <versions>`, the versions of
    /// the Pack API this Clax speaks (for each major, the highest minor).
    /// The command exits with 0 when every pack is valid, else 1.
    ///
    /// With --json, stdout has one object and stderr nothing: `{"ok",
    /// "pack_api": [version], "packs": [{"name", "hash": "sha256:…" or
    /// null}], "refusals": [{"code", "step", "file", "line" or "pointer",
    /// "message"}], "unread": <files>}`, or `{"ok": false, "error"}` when
    /// the directory could not be read; with the same exit status.
    ///
    /// Reads no Clax home and starts no daemon.
    Check(CheckArgs),
}

#[derive(clap::Args)]
pub struct CheckArgs {
    /// The clax's directory, which holds its `clax.json`. Default: the
    /// current directory.
    pub dir: Option<PathBuf>,
}

/// The Pack API versions this Clax speaks, as `clax pack check` says
/// them: for each major, the highest minor.
fn spoken() -> Vec<String> {
    SPOKEN.iter().map(ToString::to_string).collect()
}

/// Files by path from a clax's directory.
type Files = BTreeMap<String, Vec<u8>>;

/// The most bytes of `clax.json` the command reads: what a publish takes
/// of any one file (`clax_core::publish::MAX_FILE_BYTES`, 16 MiB), which
/// is all it holds `clax.json` to.
fn manifest_limit() -> u64 {
    clax_core::publish::MAX_FILE_BYTES
}

/// Reads at most `limit` bytes of the file at `path`, whose size is
/// `size`.
fn read_at_most(path: &Path, size: u64, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::with_capacity(size.min(limit) as usize);
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes)
}

/// A clax's `clax.json` and the files under its `packs/`, by path from
/// its directory, and what the check is told of them besides: each path
/// under `packs/` that is not a regular file (not followed, not read),
/// and each file read only in part. Every file is looked at before it is
/// read, and read only up to one byte over its limit
/// ([`clax_pack::file_limit`]): enough for the check to refuse its size.
fn read_clax(dir: &Path) -> Result<(Files, Disk), String> {
    let manifest = dir.join(clax_pack::CLAX_JSON);
    let meta = std::fs::symlink_metadata(&manifest)
        .ok()
        .filter(|m| m.is_file());
    let Some(meta) = meta else {
        return Err(format!(
            "{}: no {}: name a clax's directory, the one that holds its {} (a regular file)",
            dir.display(),
            clax_pack::CLAX_JSON,
            clax_pack::CLAX_JSON
        ));
    };
    if meta.len() > manifest_limit() {
        return Err(format!(
            "{}: {} bytes, and a publish takes no file over {}",
            manifest.display(),
            meta.len(),
            manifest_limit()
        ));
    }
    let settings = Settings::default();
    let mut files = BTreeMap::new();
    files.insert(
        clax_pack::CLAX_JSON.to_string(),
        read_at_most(&manifest, meta.len(), manifest_limit())?,
    );
    let mut disk = Disk::default();
    let packs = dir.join(clax_pack::PACKS_DIR);
    let Ok(meta) = std::fs::symlink_metadata(&packs) else {
        return Ok((files, disk));
    };
    if !meta.is_dir() {
        disk.not_regular.insert(clax_pack::PACKS_DIR.to_string());
        return Ok((files, disk));
    }
    let mut todo = vec![(packs, clax_pack::PACKS_DIR.to_string())];
    while let Some((path, rel)) = todo.pop() {
        let entries = std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", path.display()))?;
            // A name that is not UTF-8 keeps a replacement character,
            // which the path rules of a pack refuse.
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = format!("{rel}/{name}");
            let meta = std::fs::symlink_metadata(entry.path())
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
            if meta.is_dir() {
                todo.push((entry.path(), child));
            } else if meta.is_file() {
                // A path outside the layout is refused whatever it holds.
                let limit = clax_pack::file_limit(&child, &settings).map_or(0, |l| l as u64 + 1);
                let bytes = read_at_most(&entry.path(), meta.len(), limit)?;
                if meta.len() > bytes.len() as u64 {
                    disk.cut.insert(child.clone(), meta.len());
                }
                files.insert(child, bytes);
            } else {
                disk.not_regular.insert(child);
            }
        }
    }
    Ok((files, disk))
}

/// A refusal as a line: `<path>[:line | #pointer]: <code>: <message>`.
fn line(r: &Refusal) -> String {
    let at = match &r.at {
        Place::Whole => String::new(),
        Place::Line(n) => format!(":{n}"),
        Place::Pointer(p) => format!("#{p}"),
    };
    format!("{}{at}: {}: {}", r.file, r.code, r.message)
}

fn refusal_json(r: &Refusal) -> serde_json::Value {
    let mut v = serde_json::json!({
        "code": r.code.as_str(),
        "step": format!("{:?}", r.step),
        "file": r.file,
        "message": r.message,
    });
    match &r.at {
        Place::Whole => {}
        Place::Line(n) => v["line"] = serde_json::json!(n),
        Place::Pointer(p) => v["pointer"] = serde_json::json!(p),
    }
    v
}

/// A clax's directory read and checked: the check's report, and the
/// refusals to say with how many files' refusals are left out.
struct Checked {
    report: Report,
    refusals: Vec<Refusal>,
    unread: usize,
}

impl Checked {
    fn ok(&self) -> bool {
        self.refusals.is_empty() && self.unread == 0
    }
}

/// Reads the clax at `dir`, each file at most one byte over its limit,
/// and runs the static checks, told what the reading could not put in the
/// file map ([`clax_pack::check_read`]).
fn read_and_check(dir: &Path) -> Result<Checked, String> {
    let (files, disk) = read_clax(dir)?;
    let report = clax_pack::check_read(
        &files,
        &disk,
        &Settings::default(),
        &crate::reserved_names(),
    );
    Ok(Checked {
        refusals: report.refusals.clone(),
        unread: report.unread,
        report,
    })
}

/// Says what `clax pack check` says of `checked`; whether every pack is
/// valid.
fn say_check(cli: &crate::Cli, checked: &Result<Checked, String>) -> bool {
    let c = match checked {
        Ok(c) => c,
        Err(e) => {
            if cli.json {
                println!("{}", serde_json::json!({"ok": false, "error": e}));
            } else {
                eprintln!("error: {e}");
            }
            return false;
        }
    };
    let ok = c.ok();
    let hashes: BTreeMap<&str, String> = c
        .report
        .valid
        .iter()
        .map(|v| (v.name.as_str(), v.hash.to_string()))
        .collect();
    if cli.json {
        let packs: Vec<serde_json::Value> = c
            .report
            .packs
            .iter()
            .map(|p| serde_json::json!({"name": p.name, "hash": hashes.get(p.name.as_str())}))
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "ok": ok,
                "pack_api": spoken(),
                "packs": packs,
                "refusals": c.refusals.iter().map(refusal_json).collect::<Vec<_>>(),
                "unread": c.unread,
            })
        );
        return ok;
    }
    for r in &c.refusals {
        eprintln!("error: {}", line(r));
    }
    if c.unread > 0 {
        eprintln!(
            "error: {} more file{} with a refusal not said",
            c.unread,
            if c.unread == 1 { "" } else { "s" }
        );
    }
    for v in &c.report.valid {
        println!("{} {}", v.name, v.hash);
    }
    println!("Pack API {}", spoken().join(", "));
    ok
}

fn check(cli: &crate::Cli, a: &CheckArgs) -> bool {
    let dir = a.dir.clone().unwrap_or_else(|| PathBuf::from("."));
    say_check(cli, &read_and_check(&dir))
}

/// Runs the command. One that refuses a pack says why and ends the
/// process with 1.
pub fn run(cli: &crate::Cli, cmd: &Cmd) -> anyhow::Result<()> {
    let ok = match cmd {
        Cmd::Check(a) => check(cli, a),
    };
    if !ok {
        std::process::exit(1);
    }
    Ok(())
}

#[warn(clippy::disallowed_methods)]
#[cfg(test)]
mod tests {
    use super::*;
    use clax_pack::{Code, Step};

    #[test]
    fn a_refusal_is_one_line_with_its_place() {
        let r = |at| Refusal {
            step: Step::C16,
            code: Code::MissingCapability,
            file: "packs/board/pack.json".into(),
            at,
            message: "m".into(),
        };
        assert_eq!(
            line(&r(Place::Pointer("/needs/db".into()))),
            "packs/board/pack.json#/needs/db: missing_capability: m"
        );
        assert_eq!(
            line(&r(Place::Line(3))),
            "packs/board/pack.json:3: missing_capability: m"
        );
        assert_eq!(
            line(&r(Place::Whole)),
            "packs/board/pack.json: missing_capability: m"
        );
        assert_eq!(
            refusal_json(&r(Place::Line(3))),
            serde_json::json!({"code": "missing_capability", "step": "C16", "file": "packs/board/pack.json", "line": 3, "message": "m"})
        );
    }
}
