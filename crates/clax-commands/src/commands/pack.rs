//! `clax pack`: what the author of a clax's packs checks them with (the
//! Pack API reference, `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`).
//! `check` reads a clax's directory and runs the static checks of the
//! reference's section 11 over its `clax.json` and its `packs/`.
//!
//! It reads the files of one directory and writes text. It does not read
//! the Clax home, start or reach a daemon, or use the network.

use clax_pack::{Code, Place, Refusal, Report, SPOKEN, Settings, Step};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Check the packs of a clax, as a publish checks them.
    ///
    /// DIR is the clax's directory, the one that holds its `clax.json`
    /// (default: the current directory). Its `clax.json` and every file
    /// under its `packs/` are read; nothing else of it is. A symbolic
    /// link or any other file that is not a regular file under `packs/`
    /// is refused as `unexpected_file`, and not followed. A file that is
    /// not UTF-8 is read as it is, and refused as `not_text`.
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
/// them: `1.0`.
fn spoken() -> Vec<String> {
    SPOKEN.iter().map(ToString::to_string).collect()
}

/// Files by path from a clax's directory.
type Files = BTreeMap<String, Vec<u8>>;

/// A clax's `clax.json` and the files under its `packs/`, by path from
/// its directory, and a refusal for each path under `packs/` that is not
/// a regular file.
fn read_clax(dir: &Path) -> Result<(Files, Vec<Refusal>), String> {
    let manifest = dir.join(clax_pack::CLAX_JSON);
    if !manifest.is_file() {
        return Err(format!(
            "{}: no {}: name a clax's directory, the one that holds its {}",
            dir.display(),
            clax_pack::CLAX_JSON,
            clax_pack::CLAX_JSON
        ));
    }
    let mut files = BTreeMap::new();
    let bytes = std::fs::read(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    files.insert(clax_pack::CLAX_JSON.to_string(), bytes);
    let mut refused = Vec::new();
    let packs = dir.join(clax_pack::PACKS_DIR);
    let Ok(meta) = std::fs::symlink_metadata(&packs) else {
        return Ok((files, refused));
    };
    if !meta.is_dir() {
        refused.push(not_regular(clax_pack::PACKS_DIR.to_string()));
        return Ok((files, refused));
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
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
            if kind.is_dir() {
                todo.push((entry.path(), child));
            } else if kind.is_file() {
                let bytes = std::fs::read(entry.path())
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                files.insert(child, bytes);
            } else {
                refused.push(not_regular(child));
            }
        }
    }
    Ok((files, refused))
}

/// The refusal of a path under `packs/` that is not a regular file.
fn not_regular(path: String) -> Refusal {
    Refusal {
        step: Step::B1,
        code: Code::UnexpectedFile,
        file: path,
        at: Place::Whole,
        message: "this is a symbolic link or another file that is not a regular file: a pack holds regular files only".into(),
    }
}

/// The refusals to say: the command's own, then the check's, one at most
/// for each file, the cap kept.
fn merged(own: Vec<Refusal>, report: &Report) -> (Vec<Refusal>, usize) {
    let cap = Settings::default().refusals;
    let mut out: Vec<Refusal> = Vec::new();
    let mut unread = report.unread;
    for r in own.into_iter().chain(report.refusals.iter().cloned()) {
        if out.iter().any(|o| o.file == r.file) {
            continue;
        }
        if out.len() == cap {
            unread += 1;
            continue;
        }
        out.push(r);
    }
    (out, unread)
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

fn check(cli: &crate::Cli, a: &CheckArgs) -> bool {
    let dir = a.dir.clone().unwrap_or_else(|| PathBuf::from("."));
    let (files, own) = match read_clax(&dir) {
        Ok(read) => read,
        Err(e) => {
            if cli.json {
                println!("{}", serde_json::json!({"ok": false, "error": e}));
            } else {
                eprintln!("error: {e}");
            }
            return false;
        }
    };
    let report = clax_pack::check(&files, &Settings::default(), &crate::reserved_names());
    let (refusals, unread) = merged(own, &report);
    let ok = refusals.is_empty() && unread == 0;
    let hashes: BTreeMap<&str, String> = report
        .valid
        .iter()
        .map(|v| (v.name.as_str(), v.hash.to_string()))
        .collect();
    if cli.json {
        let packs: Vec<serde_json::Value> = report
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
                "refusals": refusals.iter().map(refusal_json).collect::<Vec<_>>(),
                "unread": unread,
            })
        );
        return ok;
    }
    for r in &refusals {
        eprintln!("error: {}", line(r));
    }
    if unread > 0 {
        eprintln!(
            "error: {unread} more file{} with a refusal not said",
            if unread == 1 { "" } else { "s" }
        );
    }
    for v in &report.valid {
        println!("{} {}", v.name, v.hash);
    }
    println!("Pack API {}", spoken().join(", "));
    ok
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

    #[test]
    fn a_path_said_by_the_command_is_not_said_again() {
        let report = Report {
            refusals: vec![
                Refusal {
                    step: Step::E3,
                    code: Code::MissingFile,
                    file: "packs/board/lib.js".into(),
                    at: Place::Whole,
                    message: "m".into(),
                },
                Refusal {
                    step: Step::E9,
                    code: Code::LibraryContent,
                    file: "packs/board/surface.d.ts".into(),
                    at: Place::Whole,
                    message: "m".into(),
                },
            ],
            unread: 0,
            packs: Vec::new(),
            valid: Vec::new(),
        };
        let (said, unread) = merged(vec![not_regular("packs/board/lib.js".into())], &report);
        let codes: Vec<&str> = said.iter().map(|r| r.code.as_str()).collect();
        assert_eq!(codes, ["unexpected_file", "library_content"]);
        assert_eq!(unread, 0);
    }
}
