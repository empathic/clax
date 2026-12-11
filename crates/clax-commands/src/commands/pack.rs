//! `clax pack`: what the author of a clax's packs checks them with (the
//! Pack API reference, `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`).
//! `check` reads a clax's directory and runs the static checks of the
//! reference's section 11 over its `clax.json` and its `packs/`; `test`
//! then runs the packs' cases (section 7), through the runner the binary
//! hands the commands (`crate::Env::pack_test`).
//!
//! `check` and `test` read the files of one directory and write text. They
//! do not read or make the Clax home, start or reach a daemon, or use the
//! network.

use clax_pack::{
    Disk, Observed, Outcome, Place, Refusal, Report, SPOKEN, Settings, Status, ValidPack, Verdict,
};
use clax_surface::json::quoted;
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
    /// Run the library tests (cases) of a clax's packs, as a publish runs
    /// them.
    ///
    /// DIR is read and checked as `clax pack check` reads and checks it;
    /// a clax it refuses is reported as `check` reports it, and the
    /// command exits with 1. Then each case of each valid pack runs as
    /// the Pack API reference's section 7.4 says: one call of its
    /// operation on a scratch store in memory seeded from the case, as
    /// its owner, in the sandbox the daemon runs scripts in, with the
    /// clock at 0 and `Math.random` seeded with 0. A case that runs out
    /// of CPU or memory is run once more, then said to be inconclusive.
    ///
    /// Stdout has a line for each case: `ok <pack>/<case>`, `FAIL
    /// <pack>/<case>: expected …, got …` (or that the documents differ),
    /// or `INCONCLUSIVE <pack>/<case>: <why>`; under a failing case, a
    /// line for each document `missing <collection>/<id>`, `unexpected
    /// <collection>/<id>` or `differs <collection>/<id>: expected …, got
    /// …`; under any case, its `console.log` lines, each `log: <line>`;
    /// `<pack>: no cases` for a pack that has none; and last, `<n> passed, <n> failed, <n> inconclusive`. Values and
    /// messages are cut short and escaped. The command exits with 0 when
    /// every case passed, else 1, an inconclusive case included.
    ///
    /// --case (repeatable) runs only the cases named, `<case>` or
    /// `<pack>/<case>`; a name that is no case is an error naming the
    /// cases there are.
    ///
    /// With --json, stdout has one object and stderr nothing: `{"ok",
    /// "packs": [{"name", "hash", "cases": [{"name", "test", "status":
    /// "passed" | "failed" | "inconclusive", "expected": {"result"} or
    /// {"error"}, "got": {"result"} or {"error": {"code", "message"}},
    /// "documents": {"missing", "unexpected", "differ": [{"path",
    /// "expected", "got"}]}, "logs", "why" (inconclusive only)}]}],
    /// "passed", "failed", "inconclusive"}`, or `check`'s object for a
    /// clax it refuses, or `{"ok": false, "error"}`.
    ///
    /// Reads and creates no Clax home, and starts and reaches no daemon.
    Test(TestArgs),
}

#[derive(clap::Args)]
pub struct TestArgs {
    /// The clax's directory, which holds its `clax.json`. Default: the
    /// current directory.
    pub dir: Option<PathBuf>,
    /// Run only this case, `<case>` or `<pack>/<case>`; repeatable.
    #[arg(long = "case", value_name = "NAME")]
    pub case: Vec<String>,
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

/// Says that the command could not go on, as `check` says a directory it
/// could not read.
fn refuse(cli: &crate::Cli, e: &str) -> bool {
    if cli.json {
        println!("{}", serde_json::json!({"ok": false, "error": e}));
    } else {
        eprintln!("error: {e}");
    }
    false
}

/// Whether `name` is a library test of `pack`: what `clax pack test`
/// runs.
fn is_test(pack: &ValidPack, name: &str) -> bool {
    pack.cases.get(name).is_some_and(|c| c.test().is_some())
}

/// The library tests `names` select of `packs`, by pack in the clax's
/// order, each pack with the names of its tests to run (every test of
/// every pack for no names).
///
/// # Errors
/// The first name that is no library test, naming the ones there are.
fn selected<'p>(
    packs: &'p [ValidPack],
    names: &[String],
) -> Result<Vec<(&'p ValidPack, Vec<String>)>, String> {
    if names.is_empty() {
        return Ok(packs.iter().map(|p| (p, Vec::new())).collect());
    }
    let mut chosen: Vec<(&ValidPack, Vec<String>)> =
        packs.iter().map(|p| (p, Vec::new())).collect();
    for name in names {
        let (pack, case) = match name.split_once('/') {
            Some((p, c)) => (Some(p), c),
            None => (None, name.as_str()),
        };
        let mut found = false;
        for (p, picked) in &mut chosen {
            if pack.is_none_or(|n| n == p.name) && is_test(p, case) {
                found = true;
                if !picked.iter().any(|c| c == case) {
                    picked.push(case.to_string());
                }
            }
        }
        if !found {
            let there: Vec<String> = packs
                .iter()
                .flat_map(|p| {
                    p.cases
                        .keys()
                        .filter(|c| is_test(p, c))
                        .map(move |c| format!("{}/{c}", p.name))
                })
                .collect();
            return Err(if there.is_empty() {
                format!(
                    "no case `{}`: this clax's packs have no cases",
                    quoted(name)
                )
            } else {
                format!(
                    "no case `{}`: the cases are {}",
                    quoted(name),
                    there.join(", ")
                )
            });
        }
    }
    Ok(chosen
        .into_iter()
        .filter(|(_, picked)| !picked.is_empty())
        .collect())
}

/// Whether a case's call ended as it expects: `expected` and `got` as
/// [`case_json`] gives them.
fn outcome_holds(expected: &serde_json::Value, got: &serde_json::Value) -> bool {
    match (expected.get("result"), got.get("result")) {
        (Some(want), Some(got)) => clax_pack::json_equal(want, got),
        _ => match (expected.get("error"), got.get("error")) {
            (Some(want), Some(got)) => Some(want) == got.get("code"),
            _ => false,
        },
    }
}

/// The most characters of a value a line shows, as `quoted` shows a
/// message's.
const VALUE_CHARS: usize = 64;

/// A JSON value as a line shows it: its JSON text as [`text`] shows it.
fn value(v: &impl serde::Serialize) -> String {
    text(&serde_json::to_string(v).unwrap_or_default())
}

/// Text that holds JSON as a line shows it: cut to [`VALUE_CHARS`]
/// characters, then `…`, and each character that would not show or would
/// break the line (a control or format character, which JSON text keeps
/// outside its own escapes) written as `\u{…}`. A quote is itself.
fn text(raw: &str) -> String {
    let mut out = String::new();
    for (i, c) in raw.chars().enumerate() {
        if i == VALUE_CHARS {
            out.push('…');
            break;
        }
        let hidden = c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
        if hidden {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// The lines `clax pack test` says of one case of `pack`, `c` as
/// [`case_json`] gives it. Each string is written as `quoted` writes a
/// message, but for why a case was inconclusive, which is written whole on
/// its line.
fn case_lines(pack: &str, c: &serde_json::Value) -> Vec<String> {
    let s = |v: &serde_json::Value| quoted(v.as_str().unwrap_or_default());
    let name = s(&c["name"]);
    let pack = quoted(pack);
    let (expected, got) = (&c["expected"], &c["got"]);
    let mut out = vec![match c["status"].as_str().unwrap_or_default() {
        "passed" => format!("ok {pack}/{name}"),
        "inconclusive" => format!(
            "INCONCLUSIVE {pack}/{name}: {}",
            crate::term::clean_line(c["why"].as_str().unwrap_or_default())
        ),
        _ if outcome_holds(expected, got) => {
            format!("FAIL {pack}/{name}: the documents differ from those expected")
        }
        _ => {
            let expected = match expected.get("result") {
                Some(r) => format!("result {}", value(r)),
                None => format!("error {}", s(&expected["error"])),
            };
            let got = match got.get("result") {
                Some(r) => format!("result {}", value(r)),
                None => format!(
                    "error {}: {}",
                    s(&got["error"]["code"]),
                    s(&got["error"]["message"])
                ),
            };
            format!("FAIL {pack}/{name}: expected {expected}, got {got}")
        }
    }];
    let each = |member: &str| {
        c["documents"][member]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    out.extend(
        each("missing")
            .iter()
            .map(|p| format!("  missing {}", s(p))),
    );
    out.extend(
        each("unexpected")
            .iter()
            .map(|p| format!("  unexpected {}", s(p))),
    );
    out.extend(each("differ").iter().map(|d| {
        format!(
            "  differs {}: expected {}, got {}",
            s(&d["path"]),
            value(&d["expected"]),
            value(&d["got"])
        )
    }));
    out.extend(
        c["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| format!("  log: {}", s(l))),
    );
    if let Some(n) = c["cut"].as_u64() {
        out.push(format!("  ({n} more not shown)"));
    }
    out
}

/// One case as `--json` says it.
fn case_json(pack: &ValidPack, name: &str, v: &Verdict, o: &Observed) -> serde_json::Value {
    let mut c = serde_json::json!({
        "name": name,
        "test": pack.cases.get(name).and_then(clax_pack::Case::test).map(|c| c.test.as_str()),
        "status": match v.status {
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Inconclusive => "inconclusive",
        },
        "expected": match &v.expected {
            Outcome::Result(r) => serde_json::json!({"result": r}),
            Outcome::Error(code) => serde_json::json!({"error": code}),
        },
        "got": match &v.got {
            Ok(r) => serde_json::json!({"result": r}),
            Err((code, message)) => serde_json::json!({"error": {"code": code, "message": message}}),
        },
        "documents": {
            "missing": v.documents.missing,
            "unexpected": v.documents.unexpected,
            "differ": v.documents.differ.iter().map(|d| serde_json::json!({
                "path": d.path, "expected": d.expected, "got": d.got,
            })).collect::<Vec<_>>(),
        },
        "logs": o.logs,
    });
    if v.status == Status::Inconclusive {
        c["why"] = serde_json::json!(v.why);
    }
    c
}

fn test(cli: &crate::Cli, a: &TestArgs) -> bool {
    let dir = a.dir.clone().unwrap_or_else(|| PathBuf::from("."));
    let checked = read_and_check(&dir);
    let c = match &checked {
        Ok(c) if c.ok() => c,
        _ => {
            say_check(cli, &checked);
            return false;
        }
    };
    let Some(run_cases) = crate::pack_test() else {
        return refuse(cli, "this build runs no pack's cases");
    };
    let chosen = match selected(&c.report.valid, &a.case) {
        Ok(chosen) => chosen,
        Err(e) => return refuse(cli, &e),
    };
    let (mut passed, mut failed, mut inconclusive) = (0, 0, 0);
    let mut packs = Vec::new();
    for (pack, names) in chosen {
        let results = run_cases(pack, &c.report.valid, &names);
        let mut cases = Vec::new();
        if results.is_empty() && !cli.json {
            println!("{}: no cases", pack.name);
        }
        for (name, v, o) in &results {
            match v.status {
                Status::Passed => passed += 1,
                Status::Failed => failed += 1,
                Status::Inconclusive => inconclusive += 1,
            }
            let case = case_json(pack, name, v, o);
            if !cli.json {
                for l in case_lines(&pack.name, &case) {
                    println!("{l}");
                }
            }
            cases.push(case);
        }
        packs.push(serde_json::json!({
            "name": pack.name,
            "hash": pack.hash.to_string(),
            "cases": cases,
        }));
    }
    let ok = failed == 0 && inconclusive == 0;
    if cli.json {
        println!(
            "{}",
            serde_json::json!({
                "ok": ok,
                "packs": packs,
                "passed": passed,
                "failed": failed,
                "inconclusive": inconclusive,
            })
        );
    } else {
        println!("{passed} passed, {failed} failed, {inconclusive} inconclusive");
    }
    ok
}

/// Runs the command. One that refuses a pack says why and ends the
/// process with 1.
pub fn run(cli: &crate::Cli, cmd: &Cmd) -> anyhow::Result<()> {
    let ok = match cmd {
        Cmd::Check(a) => check(cli, a),
        Cmd::Test(a) => test(cli, a),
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

    #[test]
    fn a_value_is_cut_short_and_hides_nothing() {
        assert_eq!(value(&serde_json::json!({"a": 1})), r#"{"a":1}"#);
        assert_eq!(
            value(&serde_json::json!("a\u{202e}b\u{7f}")),
            "\"a\\u{202e}b\\u{7f}\""
        );
        let long = value(&"x".repeat(100));
        assert_eq!(long.chars().count(), VALUE_CHARS + 1);
        assert!(long.ends_with('…'));
    }
}
