//! `clax pack`: what the author of a clax's packs checks them with (the
//! Pack API reference, `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`).
//! `check` reads a clax's directory and runs the static checks of the
//! reference's section 11 over its `clax.json` and its `packs/`; `test`
//! then runs the packs' cases (section 7), through the runner the binary
//! hands the commands (`crate::Env::pack_test`).
//!
//! `check` and `test` read the files of one directory and write text. They
//! do not read or make the Clax home, start or reach a daemon, or use the
//! network. `eval` runs a clax's evals, which need a model and credits:
//! only the daemon holds them, so it asks the daemon (`/api/artifacts/
//! <id>/packs/<name>/evals`) as the other commands that reach it do.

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
    /// after a pack's cases, a line `skip <pack>/<case> is an eval, …` for
    /// each eval (Pack API 1.1), which runs a model and which this command
    /// does not run; `<pack>: no cases` for a pack that has none; and
    /// last, `<n> passed, <n> failed, <n> inconclusive`. Values and
    /// messages are cut short and escaped. The command exits with 0 when
    /// every case passed, else 1, an inconclusive case included.
    ///
    /// --case (repeatable) runs only the cases named, `<case>` or
    /// `<pack>/<case>`; a name that is no case is an error naming the
    /// cases there are, and one that is an eval an error saying so.
    ///
    /// With --json, stdout has one object and stderr nothing: `{"ok",
    /// "packs": [{"name", "hash", "evals_skipped": [<case>], "cases": [{"name", "test", "status":
    /// "passed" | "failed" | "inconclusive", "expected": {"result"} or
    /// {"error"}, "got": {"result"} or {"error": {"code", "message"}},
    /// "documents": {"missing", "unexpected", "differ": [{"path",
    /// "expected", "got"}]}, "logs", "why" (inconclusive only)}]}],
    /// "passed", "failed", "inconclusive"}`, or `check`'s object for a
    /// clax it refuses, or `{"ok": false, "error"}`.
    ///
    /// Reads and creates no Clax home, and starts and reaches no daemon.
    Test(TestArgs),
    /// Run the evals of a clax's pack: its agents, with a model, on
    /// fixture documents (the Pack API reference, 7.7).
    ///
    /// ARTIFACT is the clax (its ID or URL) and PACK one of its packs, in
    /// force: the evals run at the hash approved, read from the version
    /// that carried it. Each trial is a run of the case's agent on a
    /// scratch store of its own, never the clax's documents, paid for in
    /// your credits as your runs are. The daemon runs them; one is
    /// started as other commands start it.
    ///
    /// First the command asks the daemon for the plan (a dry run, which
    /// starts nothing) and says it: `<pack>@<hash> on <build>, <n> cases,
    /// tiers <tiers>` and `<runs> runs, at most <credits> credits`, then
    /// asks to go on, unless --yes says so. The start names that plan's
    /// hash and most credits, and runs only that plan: the daemon refuses
    /// it (`plan_changed`, saying what changed) when the pack's hash in
    /// force or the most its runs may spend has changed since; run the
    /// command again to see the plan as it is now. A pack's eval cases are
    /// run here, never by `clax pack test` or a publish. It then prints a
    /// line for each trial as it ends: `<case> <tier> trial <n>: ok`,
    /// `FAIL` or `INCONCLUSIVE`. Last, one line a case: each tier's passes
    /// over its trials with `ok`, `FAIL` or `INCONCLUSIVE`, then `cheapest
    /// passing: <tier>` (or `passes at no tier`); under it each failing
    /// trial's first failure; and `<n> of <m> evals pass at some tier;
    /// <credits> credits spent`. The command exits with 0 when every case
    /// passes at some tier, else 1.
    ///
    /// --case (repeatable) runs only those cases. --tier (repeatable)
    /// chooses among each case's own tiers, never adding one: a case with
    /// none of them is left out, and only the tiers that run are checked
    /// against the models this Clax has. --trials runs that many trials at
    /// each tier instead of the case's: a case then passes at a tier when
    /// as many pass as its `pass` says, or all of them when that is fewer.
    ///
    /// The daemon refuses a plan with more runs than a person may have
    /// live (16); your runs of other evals that have not ended are counted
    /// only when the eval starts, so a plan it said may still be refused
    /// then (`too_many_runs`).
    ///
    /// An eval cancelled while it runs (`DELETE …/evals/<eval>`) is
    /// followed until each trial it stopped is judged (inconclusive): every
    /// trial is printed, and a line says the eval was cancelled. When the
    /// clax is deleted its evals stop and go: the command says the eval is
    /// gone.
    ///
    /// With --json (which needs --yes), stdout has one object: `{ok, eval,
    /// pack, hash, build, status, cases: [{name, tiers: [{tier, trials,
    /// passed, failed, inconclusive, status, failures}], cheapest}],
    /// credits_milli}`, with the same exit status.
    Eval(EvalArgs),
}

#[derive(clap::Args)]
pub struct EvalArgs {
    /// The clax: its ID or URL.
    pub artifact: String,
    /// The pack whose evals to run.
    pub pack: String,
    /// Run only this case; repeatable.
    #[arg(long = "case", value_name = "NAME")]
    pub case: Vec<String>,
    /// Run only at this tier (`quick`, `default`, `complex`); repeatable.
    #[arg(long = "tier", value_name = "TIER")]
    pub tier: Vec<String>,
    /// Trials at each tier, instead of each case's own.
    #[arg(long)]
    pub trials: Option<u32>,
    /// Go on without asking.
    #[arg(long, short = 'y')]
    pub yes: bool,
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
/// them: `1.0`.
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
/// file map ([`clax_pack::check_read`]): what both `check` and `test`
/// start with.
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
/// runs. An eval (Pack API 1.1) runs a model, and is not one.
fn is_test(pack: &ValidPack, name: &str) -> bool {
    pack.cases.get(name).is_some_and(|c| c.test().is_some())
}

/// The evals of `pack` (Pack API 1.1, reference 7.7), in name order:
/// cases `clax pack test` does not run.
fn evals(pack: &ValidPack) -> Vec<&str> {
    pack.cases
        .iter()
        .filter(|(_, c)| c.eval().is_some())
        .map(|(n, _)| n.as_str())
        .collect()
}

/// What `clax pack test` says of the eval `<pack>/<name>` it does not run:
/// the line for an eval it skips, and the end of the error for one
/// `--case` names.
fn eval_words(pack: &str, name: &str) -> String {
    format!(
        "{pack}/{name} is an eval, which runs a model: `clax pack test` runs library tests \
         only (evals are run by `clax pack eval`)"
    )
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
        if !found
            && let Some(p) = packs
                .iter()
                .find(|p| pack.is_none_or(|n| n == p.name) && evals(p).contains(&case))
        {
            return Err(format!("no case to run: {}", eval_words(&p.name, case)));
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
/// [`case_json`] gives it; a publish refused for its packs' tests says
/// each case of the refusal (`crate::commands::publish`) by the same
/// lines, from the daemon's report of it, which has its shape. Each
/// string is written as `quoted` writes a message, but for why a case
/// was inconclusive, which is written whole on its line.
pub(crate) fn case_lines(pack: &str, c: &serde_json::Value) -> Vec<String> {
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
        // The evals a run of every case of the pack leaves out, each said.
        let skipped = if names.is_empty() {
            evals(pack)
        } else {
            Vec::new()
        };
        if results.is_empty() && skipped.is_empty() && !cli.json {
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
        if !cli.json {
            for name in &skipped {
                println!("skip {}", eval_words(&pack.name, name));
            }
        }
        packs.push(serde_json::json!({
            "name": pack.name,
            "hash": pack.hash.to_string(),
            "cases": cases,
            "evals_skipped": skipped,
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

/// The hash as a line shows it: `sha256:` and its first 4 hex digits.
fn short_hash(hash: &str) -> String {
    let hex = hash.strip_prefix("sha256:").unwrap_or(hash);
    format!("sha256:{}…", &hex[..hex.len().min(4)])
}

/// Credits from milli-credits, as a line shows them: `41.2`.
fn credits(milli: i64) -> String {
    format!("{:.1}", milli as f64 / 1000.0)
}

/// `ok`, `FAIL` or `INCONCLUSIVE`, as a verdict or a status reads.
fn word(status: &str) -> &'static str {
    match status {
        "passed" => "ok",
        "failed" => "FAIL",
        _ => "INCONCLUSIVE",
    }
}

/// The lines `clax pack eval` ends with for `eval`'s state (a line a
/// case, its failing trials' first failures under it, and the counts),
/// and whether every case passes at some tier of an eval that ended.
fn eval_lines(eval: &serde_json::Value) -> (Vec<String>, bool) {
    let cases = eval["cases"].as_array().cloned().unwrap_or_default();
    let width = cases
        .iter()
        .filter_map(|c| c["name"].as_str())
        .map(str::len)
        .max()
        .unwrap_or(0);
    let mut lines = Vec::new();
    let mut passing = 0;
    for c in &cases {
        let name = c["name"].as_str().unwrap_or_default();
        let tiers: Vec<String> = c["tiers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| {
                format!(
                    "{} {}/{} {}",
                    t["tier"].as_str().unwrap_or_default(),
                    t["passed"],
                    t["trials"],
                    word(t["status"].as_str().unwrap_or_default())
                )
            })
            .collect();
        let cheapest = match c["cheapest"].as_str() {
            Some(t) => {
                passing += 1;
                format!("cheapest passing: {t}")
            }
            None => "passes at no tier".to_string(),
        };
        lines.push(format!("{name:width$}  {}   {cheapest}", tiers.join("   ")));
        for t in c["tiers"].as_array().into_iter().flatten() {
            let tier = t["tier"].as_str().unwrap_or_default();
            for f in t["failures"].as_array().into_iter().flatten() {
                let first = f["failures"].as_array().and_then(|fs| fs.first());
                let why = match (first, f["why"].as_str()) {
                    (Some(x), _) => format!(
                        "{}: {}, got {}",
                        quoted(x["assertion"].as_str().unwrap_or_default()),
                        text(x["expected"].as_str().unwrap_or_default()),
                        text(x["got"].as_str().unwrap_or_default())
                    ),
                    (None, Some(why)) => format!("inconclusive: {}", quoted(why)),
                    (None, None) => "inconclusive".to_string(),
                };
                lines.push(format!("  {tier} trial {}: {why}", f["trial"]));
            }
        }
    }
    if eval["status"].as_str() == Some("cancelled") {
        lines.push("the eval was cancelled: each trial it stopped is inconclusive".to_string());
    }
    let spent = credits(eval["credits_milli"].as_i64().unwrap_or(0));
    lines.push(format!(
        "{passing} of {} evals pass at some tier; {spent} credits spent",
        cases.len()
    ));
    let ok =
        !cases.is_empty() && passing == cases.len() && eval["status"].as_str() == Some("ended");
    (lines, ok)
}

/// `eval`'s state as `--json` says it.
fn eval_json(eval: &serde_json::Value, ok: bool) -> serde_json::Value {
    let cases: Vec<serde_json::Value> = eval["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let tiers: Vec<serde_json::Value> = c["tiers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    serde_json::json!({
                        "tier": t["tier"], "trials": t["trials"], "passed": t["passed"],
                        "failed": t["failed"], "inconclusive": t["inconclusive"],
                        "status": t["status"], "failures": t["failures"],
                    })
                })
                .collect();
            serde_json::json!({"name": c["name"], "tiers": tiers, "cheapest": c["cheapest"]})
        })
        .collect();
    serde_json::json!({
        "ok": ok,
        "eval": eval["eval"],
        "pack": eval["pack"],
        "hash": eval["hash"],
        "build": eval["build"],
        "status": eval["status"],
        "cases": cases,
        "credits_milli": eval["credits_milli"],
    })
}

/// Asks on the terminal whether to go on: true for `y` or `yes`.
fn confirmed(question: &str) -> bool {
    use std::io::Write as _;
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What `plan` makes and the most it may spend, as the command says it
/// before it asks: `2 runs, at most 100 credits`.
fn spend_line(plan: &serde_json::Value) -> String {
    let runs = plan["runs"].as_u64().unwrap_or(0);
    format!(
        "{runs} run{}, at most {} credits",
        if runs == 1 { "" } else { "s" },
        plan["max_credits"]
    )
}

/// The tiers `plan`'s cases run at, each once, in the order first named.
fn plan_tiers(plan: &serde_json::Value) -> Vec<String> {
    let mut tiers: Vec<String> = Vec::new();
    for t in plan["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|c| c["tiers"].as_array().into_iter().flatten())
        .filter_map(|t| t.as_str())
    {
        if !tiers.iter().any(|x| x == t) {
            tiers.push(t.to_string());
        }
    }
    tiers
}

/// `e`, a read of eval `eid` of clax `id` that failed, as the command
/// says it: a 404 is the clax deleted while the eval ran, which stops the
/// eval and removes it, or the eval removed; any other error is `e`.
fn gone(e: anyhow::Error, id: &str, eid: &str) -> anyhow::Error {
    match e.downcast_ref::<crate::remote::Refused>() {
        Some(r) if r.status == 404 => anyhow::anyhow!(
            "the eval {eid} is gone: the clax {id} was deleted, which stops its evals and \
             removes them, or the eval was removed"
        ),
        _ => e,
    }
}

/// Whether `state`, an eval's as the daemon shows it, will change no
/// more: it is not running and every trial is judged. A cancelled eval
/// ends before the trials it stopped are judged; each is judged once its
/// run has ended.
fn settled(state: &serde_json::Value) -> bool {
    state["status"].as_str() != Some("running")
        && state["trials"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|t| !t["verdict"].is_null())
}

/// Reads an eval's state with `read` (given how long the read may wait
/// for the next trial: the first not at all, each after `longest`) until
/// it is [`settled`], telling `say` a line for each trial as it is judged
/// (`<case> <tier> trial <n>: ok`); the state it settled at.
fn follow_eval(
    mut read: impl FnMut(u64) -> anyhow::Result<serde_json::Value>,
    longest: u64,
    mut say: impl FnMut(String),
) -> anyhow::Result<serde_json::Value> {
    let mut said: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    let mut wait = 0;
    loop {
        let state = read(wait)?;
        wait = longest;
        for t in state["trials"].as_array().into_iter().flatten() {
            let (Some(ordinal), Some(verdict)) = (t["ordinal"].as_u64(), t["verdict"].as_str())
            else {
                continue;
            };
            if said.insert(ordinal) {
                say(format!(
                    "{} {} trial {}: {}",
                    t["case"].as_str().unwrap_or_default(),
                    t["tier"].as_str().unwrap_or_default(),
                    t["trial"],
                    word(verdict)
                ));
            }
        }
        if settled(&state) {
            return Ok(state);
        }
    }
}

fn eval(cli: &crate::Cli, home: &clax_core::Home, a: &EvalArgs) -> anyhow::Result<bool> {
    if cli.json && !a.yes {
        anyhow::bail!("--json asks nothing: pass --yes to start the eval");
    }
    let id = super::open::id_from(&a.artifact)?;
    let c = crate::client::Client::connect(home, cli.port_for(home)?)?;
    let path = format!("/api/artifacts/{id}/packs/{}/evals", a.pack);
    let mut ask = serde_json::json!({});
    if !a.case.is_empty() {
        ask["cases"] = serde_json::json!(a.case);
    }
    if !a.tier.is_empty() {
        ask["tiers"] = serde_json::json!(a.tier);
    }
    if let Some(n) = a.trials {
        ask["trials"] = serde_json::json!(n);
    }
    let mut dry = ask.clone();
    dry["dry_run"] = serde_json::json!(true);
    let plan = c.post(&path, &dry)?["plan"].clone();
    let n_cases = plan["cases"].as_array().map_or(0, Vec::len);
    if !cli.json {
        println!(
            "{}@{} on {}, {n_cases} case{}, tiers {}",
            a.pack,
            short_hash(plan["hash"].as_str().unwrap_or_default()),
            plan["build"].as_str().unwrap_or_default(),
            if n_cases == 1 { "" } else { "s" },
            plan_tiers(&plan).join(" ")
        );
        println!("{}", spend_line(&plan));
    }
    if !a.yes && !confirmed("Start the eval?") {
        println!("not started");
        return Ok(false);
    }
    // The start names the plan it was told, and runs only that.
    ask["hash"] = plan["hash"].clone();
    ask["max_credits"] = plan["max_credits"].clone();
    let started =
        c.post(&path, &ask)
            .map_err(|e| match e.downcast_ref::<crate::remote::Refused>() {
                Some(r) if r.code == "plan_changed" => {
                    anyhow::anyhow!("{e}\nrun the command again: it says the plan as it is now")
                }
                _ => e,
            })?;
    let eid = started["eval"]["eval"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("the daemon named no eval"))?
        .to_string();
    // Each read of the eval's state waits for its next trial as long as the
    // daemon says a read may, the first not at all; the request is given
    // that wait on top of its own time.
    let longest = started["wait_ms"].as_u64().unwrap_or(0);
    let state = follow_eval(
        |wait| {
            let state = c
                .request_with(
                    reqwest::Method::GET,
                    &format!("{path}/{eid}?wait_ms={wait}"),
                    None,
                    Some(crate::client::REQUEST_TIMEOUT + std::time::Duration::from_millis(wait)),
                    &[],
                )
                .map_err(|e| gone(e, &id, &eid))?;
            Ok(state["eval"].clone())
        },
        longest,
        |line| {
            if !cli.json {
                println!("{line}");
            }
        },
    )?;
    let (lines, ok) = eval_lines(&state);
    if cli.json {
        println!("{}", eval_json(&state, ok));
    } else {
        for l in lines {
            println!("{l}");
        }
    }
    Ok(ok)
}

/// Runs the command. One that refuses a pack says why and ends the
/// process with 1.
pub fn run(cli: &crate::Cli, home: &clax_core::Home, cmd: &Cmd) -> anyhow::Result<()> {
    let ok = match cmd {
        Cmd::Check(a) => check(cli, a),
        Cmd::Test(a) => test(cli, a),
        Cmd::Eval(a) => eval(cli, home, a)?,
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

    /// A cancelled eval is followed until each trial it stopped is judged:
    /// every trial is said, and so is the cancel.
    #[test]
    fn a_cancelled_eval_is_followed_until_every_trial_is_judged() {
        let trial = |n: u64, verdict: Option<&str>| {
            serde_json::json!({"ordinal": n, "case": "groom", "tier": "quick", "trial": n,
                "verdict": verdict})
        };
        let state = |status: &str, verdicts: [Option<&str>; 3]| {
            let trials: Vec<serde_json::Value> = (1..=3)
                .map(|n| trial(n, verdicts[usize::try_from(n - 1).unwrap()]))
                .collect();
            serde_json::json!({"status": status, "trials": trials, "credits_milli": 0,
                "cases": [{"name": "groom", "cheapest": null, "tiers": [{"tier": "quick",
                "trials": 3, "passed": 0, "status": "inconclusive", "failures": []}]}]})
        };
        let mut reads = vec![
            state("running", [Some("failed"), None, None]),
            state("cancelled", [Some("failed"), None, None]),
            state("cancelled", [Some("failed"), Some("inconclusive"), None]),
            state(
                "cancelled",
                [Some("failed"), Some("inconclusive"), Some("inconclusive")],
            ),
        ]
        .into_iter();
        let mut waits = Vec::new();
        let mut said = Vec::new();
        let end = follow_eval(
            |wait| {
                waits.push(wait);
                Ok(reads.next().expect("read past the eval's end"))
            },
            50,
            |line| said.push(line),
        )
        .unwrap();
        assert_eq!(waits, [0, 50, 50, 50]);
        assert_eq!(
            said,
            [
                "groom quick trial 1: FAIL",
                "groom quick trial 2: INCONCLUSIVE",
                "groom quick trial 3: INCONCLUSIVE",
            ]
        );
        let (lines, ok) = eval_lines(&end);
        assert!(!ok);
        assert!(
            lines.contains(
                &"the eval was cancelled: each trial it stopped is inconclusive".to_string()
            ),
            "{lines:?}"
        );
    }

    /// A failing trial's first failure is said as `clax pack test` says a
    /// value: its JSON as it is, not escaped.
    #[test]
    fn a_trial_s_failure_shows_its_json_unescaped() {
        let state = serde_json::json!({"status": "ended", "credits_milli": 0, "cases": [{
        "name": "groom", "cheapest": null, "tiers": [{"tier": "quick", "trials": 1,
        "passed": 0, "status": "failed", "failures": [{"trial": 1, "failures": [{
            "assertion": "expect.result",
            "expected": "a result matching {\"finished\":{\"min\":1}}",
            "got": "{\"finished\":[]}",
        }]}]}]}]});
        let (lines, _) = eval_lines(&state);
        assert_eq!(
            lines[1],
            r#"  quick trial 1: expect.result: a result matching {"finished":{"min":1}}, got {"finished":[]}"#
        );
    }

    /// A read that finds the eval gone says so, by the eval and the clax.
    #[test]
    fn an_eval_that_is_gone_is_said_to_be() {
        let refused = |status| -> anyhow::Error {
            crate::remote::Refused {
                status,
                code: "not_found".into(),
                message: "not found".into(),
            }
            .into()
        };
        assert_eq!(
            gone(refused(404), "abc", "01E").to_string(),
            "the eval 01E is gone: the clax abc was deleted, which stops its evals and \
             removes them, or the eval was removed"
        );
        assert_eq!(
            gone(refused(500), "abc", "01E").to_string(),
            "not_found: not found"
        );
    }

    #[test]
    fn the_plan_says_its_runs_in_the_singular_or_plural() {
        let line = |runs: u64| spend_line(&serde_json::json!({"runs": runs, "max_credits": 50}));
        assert_eq!(line(1), "1 run, at most 50 credits");
        assert_eq!(line(3), "3 runs, at most 50 credits");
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
