//! Which clax the plugins run, and the `bin` setting that names one.
//!
//! The plugins' wrapper (`scripts/ensure-clax.sh`, copied into each plugin)
//! runs, in order: `$CLAX_BIN`; the `bin` setting in the home's
//! `config.toml`; the managed install of the release the plugin pins,
//! `<home>/bin/<version>/clax`, downloading it when it is missing. [`resolve`]
//! answers the same question without downloading, for `clax bin` and
//! `clax doctor --agent`. [`set`] and [`clear`] edit the setting, writing
//! only the one-line form the wrapper reads ([`clax_core::config::bin_line`]).

use clax_core::Home;
use clax_core::config::{FILE, bin_line, bin_path_ok};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The wrapper this binary was built with; the plugins carry copies.
pub fn launcher() -> &'static str {
    crate::embedded().launcher()
}

/// How long a `clax --version` may take.
pub const VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// The first line `exe --version` prints, or None when it cannot run or
/// takes longer than [`VERSION_TIMEOUT`] (it is then killed).
pub fn version_line(exe: &Path) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    out.lines().next().map(str::to_string)
}

/// `exe`'s version line when it names clax.
fn clax_version(exe: &Path) -> Option<String> {
    version_line(exe).filter(|l| l.starts_with("clax "))
}

/// The release a wrapper's text pins (`PINNED_VERSION="X.Y.Z"`), or None
/// when it pins none.
pub fn pinned_version(launcher: &str) -> Option<String> {
    launcher
        .lines()
        .find_map(|l| l.strip_prefix("PINNED_VERSION=\"")?.strip_suffix('"'))
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// The four per-target archive checksum variables in `scripts/ensure-clax.sh`.
const SHA256_VARS: [&str; 4] = [
    "SHA256_AARCH64_APPLE_DARWIN",
    "SHA256_X86_64_APPLE_DARWIN",
    "SHA256_X86_64_UNKNOWN_LINUX_MUSL",
    "SHA256_AARCH64_UNKNOWN_LINUX_MUSL",
];

#[derive(Debug, PartialEq, Eq)]
struct ParsedLauncher {
    /// The script text with each of the five pin/checksum assignment lines
    /// replaced by a fixed placeholder, preserving line endings.
    body: String,
    /// Value of `PINNED_VERSION="..."`.
    pin: String,
    /// Values of the four `SHA256_*="..."` variables in [`SHA256_VARS`] order.
    sha256s: [String; 4],
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Parses `text` into its pin values and normalized script body. Returns
/// `None` if any of the five pin/checksum assignment lines is missing or
/// duplicated.
fn parse_launcher(text: &str) -> Option<ParsedLauncher> {
    let mut pin: Option<String> = None;
    let mut sha256s: [Option<String>; 4] = Default::default();
    let mut body = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (raw, eol) = match line.strip_suffix('\n') {
            Some(r) => (r, "\n"),
            None => (line, ""),
        };
        if let Some(val) = raw
            .strip_prefix("PINNED_VERSION=\"")
            .and_then(|r| r.strip_suffix('"'))
            && !val.contains('"')
        {
            if pin.is_some() {
                return None;
            }
            pin = Some(val.to_string());
            body.push_str("PINNED_VERSION=\"<PIN>\"");
            body.push_str(eol);
            continue;
        }
        let mut matched_sha = false;
        for (idx, var) in SHA256_VARS.iter().enumerate() {
            if let Some(rest) = raw.strip_prefix(var)
                && let Some(val) = rest.strip_prefix("=\"").and_then(|r| r.strip_suffix('"'))
                && !val.contains('"')
            {
                if sha256s[idx].is_some() {
                    return None;
                }
                sha256s[idx] = Some(val.to_string());
                body.push_str(var);
                body.push_str("=\"<SHA256>\"");
                body.push_str(eol);
                matched_sha = true;
                break;
            }
        }
        if !matched_sha {
            body.push_str(line);
        }
    }
    Some(ParsedLauncher {
        body,
        pin: pin?,
        sha256s: [
            sha256s[0].take()?,
            sha256s[1].take()?,
            sha256s[2].take()?,
            sha256s[3].take()?,
        ],
    })
}

/// Rewrites `PINNED_VERSION` to `version` and clears all four `SHA256_*`
/// lines in `embedded_launcher`, preserving the rest of the script verbatim.
fn rewrite_launcher_pin(embedded_launcher: &str, version: &str) -> String {
    let mut out = String::with_capacity(embedded_launcher.len() + version.len());
    for line in embedded_launcher.split_inclusive('\n') {
        let (raw, eol) = match line.strip_suffix('\n') {
            Some(r) => (r, "\n"),
            None => (line, ""),
        };
        if raw
            .strip_prefix("PINNED_VERSION=\"")
            .and_then(|r| r.strip_suffix('"'))
            .is_some_and(|v| !v.contains('"'))
        {
            out.push_str("PINNED_VERSION=\"");
            out.push_str(version);
            out.push('"');
            out.push_str(eol);
            continue;
        }
        if let Some(var) = SHA256_VARS.iter().find(|var| {
            raw.strip_prefix(*var)
                .and_then(|r| r.strip_prefix("=\""))
                .and_then(|r| r.strip_suffix('"'))
                .is_some_and(|v| !v.contains('"'))
        }) {
            out.push_str(var);
            out.push_str("=\"\"");
            out.push_str(eol);
            continue;
        }
        out.push_str(line);
    }
    out
}

/// The `host/ensure-clax.sh` written by `clax extension install`: keeps
/// `embedded_launcher` verbatim when it already pins `version` with four valid
/// 64-hex `SHA256_*` values (for example a build from `main` after carry), and
/// otherwise rewrites `PINNED_VERSION` to `version` with all four `SHA256_*`
/// empty (so an existing verified managed install of `version` runs while
/// downloads without checksums remain refused).
pub fn host_wrapper(embedded_launcher: &str, version: &str) -> String {
    if let Some(parsed) = parse_launcher(embedded_launcher)
        && parsed.pin == version
        && parsed.sha256s.iter().all(|s| is_sha256_hex(s))
    {
        return embedded_launcher.to_string();
    }
    rewrite_launcher_pin(embedded_launcher, version)
}

/// True when `launcher_text` carries a non-empty `PINNED_VERSION` and four
/// valid 64-hex `SHA256_*` archive checksums.
pub fn launcher_has_checksums(launcher_text: &str) -> bool {
    parse_launcher(launcher_text)
        .is_some_and(|p| !p.pin.is_empty() && p.sha256s.iter().all(|s| is_sha256_hex(s)))
}

/// True when an installed `host/ensure-clax.sh` is current for `version`: its
/// script body matches `embedded_launcher`, its `PINNED_VERSION` equals
/// `version`, and its four `SHA256_*` values are either all empty or all valid
/// 64-hex digests.
pub fn launcher_matches_host(installed: &str, embedded_launcher: &str, version: &str) -> bool {
    let (Some(inst), Some(emb)) = (parse_launcher(installed), parse_launcher(embedded_launcher))
    else {
        return false;
    };
    if inst.body != emb.body || inst.pin != version {
        return false;
    }
    let all_empty = inst.sha256s.iter().all(String::is_empty);
    let all_valid = inst.sha256s.iter().all(|s| is_sha256_hex(s));
    all_empty || all_valid
}

/// Validates an installed plugin's `scripts/ensure-clax.sh` against this
/// binary's `embedded_launcher` and `binary_version`.
///
/// Accepts a matching script body when either:
/// - `PINNED_VERSION` is empty and all four `SHA256_*` are empty (`clax init`
///   from an unpinned release binary), or
/// - `PINNED_VERSION` equals `binary_version` and all four `SHA256_*` are
///   valid 64-hex digests (marketplace plugins after carry, or `main` builds).
pub fn check_plugin_launcher(
    installed: &str,
    embedded_launcher: &str,
    binary_version: &str,
) -> Result<(), String> {
    let (Some(inst), Some(emb)) = (parse_launcher(installed), parse_launcher(embedded_launcher))
    else {
        return Err("its scripts/ensure-clax.sh differs from this clax's".into());
    };
    if inst.body != emb.body {
        return Err("its scripts/ensure-clax.sh differs from this clax's".into());
    }
    let all_empty = inst.sha256s.iter().all(String::is_empty);
    let all_valid = inst.sha256s.iter().all(|s| is_sha256_hex(s));
    if inst.pin.is_empty() {
        if all_empty {
            Ok(())
        } else {
            Err(
                "its scripts/ensure-clax.sh has stray SHA256 checksums with no pinned version"
                    .into(),
            )
        }
    } else if inst.pin != binary_version {
        Err(format!(
            "its scripts/ensure-clax.sh pins {}, not {binary_version}",
            inst.pin
        ))
    } else if all_valid {
        Ok(())
    } else {
        Err(format!(
            "its scripts/ensure-clax.sh pins {binary_version} without valid SHA256 checksums"
        ))
    }
}

/// True when the line assigns the top-level key `bin`, in any TOML spelling.
fn assigns_bin(line: &str) -> bool {
    let l = line.trim_start();
    ["bin", "\"bin\"", "'bin'"].iter().any(|k| {
        l.strip_prefix(k)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    })
}

/// True when the line starts a table (`[x]` or `[[x]]`).
fn starts_table(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// The `bin` setting as the wrapper reads it from config.toml's text: None
/// when no line before the first table assigns `bin`; the path when exactly
/// one does, as [`bin_line`] writes it; otherwise the offending line.
pub fn wrapper_setting(text: &str) -> Option<Result<String, String>> {
    let lines: Vec<&str> = text
        .lines()
        .take_while(|l| !starts_table(l))
        .filter(|l| assigns_bin(l))
        .collect();
    let first = *lines.first()?;
    let path = first
        .strip_prefix("bin = \"")
        .and_then(|r| r.strip_suffix('"'))
        .filter(|p| bin_path_ok(p) && lines.len() == 1);
    Some(match path {
        Some(p) => Ok(p.to_string()),
        None if lines.len() > 1 => Err(format!("{first} (and {} more)", lines.len() - 1)),
        None => Err(first.to_string()),
    })
}

/// Where the managed install of `version` lives in `home`.
pub fn managed_dir(home: &Home, version: &str) -> PathBuf {
    home.root().join("bin").join(version)
}

/// The sha256 of the file at `p`, in lowercase hex.
fn sha256_hex(p: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(p).ok()?;
    Some(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Why the managed install in `dir` is not valid for `version`, or None when
/// it is: as the wrapper checks it, the binary's sha256 against the record
/// beside it first, then its `--version`.
pub fn managed_problem(dir: &Path, version: &str) -> Option<String> {
    let bin = dir.join("clax");
    if !bin.is_file() {
        return Some("not installed".into());
    }
    let recorded = std::fs::read_to_string(dir.join("clax.sha256")).unwrap_or_default();
    let recorded = recorded.trim_end_matches('\n');
    if !is_sha256_hex(recorded) {
        return Some("its sha256 record is missing or malformed".into());
    }
    if sha256_hex(&bin).as_deref() != Some(recorded) {
        return Some("its sha256 does not match the one recorded at install".into());
    }
    match version_line(&bin) {
        Some(l) if l == format!("clax {version}") => None,
        Some(l) => Some(format!("`--version` printed '{l}', not 'clax {version}'")),
        None => Some("`--version` did not run".into()),
    }
}

/// What the plugins' wrapper would run.
#[derive(Debug)]
pub struct Resolution {
    /// The binary, when the wrapper would run one (or install one: see
    /// `pending`).
    pub path: Option<PathBuf>,
    /// Its `--version` line, when it runs.
    pub version: Option<String>,
    /// `env` (CLAX_BIN), `config` (the `bin` setting), `managed` (the pinned
    /// release) or `none`.
    pub source: &'static str,
    /// Why this binary, or why none.
    pub why: String,
    /// The managed install is missing or invalid; the wrapper's next MCP
    /// start or CLI run installs it.
    pub pending: bool,
    /// False when the wrapper would fail: a CLAX_BIN or `bin` setting that
    /// is not a usable clax, or no binary named and no release pinned.
    pub ok: bool,
}

impl Resolution {
    pub fn to_json(&self) -> Value {
        json!({
            "path": self.path,
            "version": self.version,
            "source": self.source,
            "why": self.why,
            "pending_install": self.pending,
            "ok": self.ok,
        })
    }

    /// One line: the binary, its version and why it is the one.
    pub fn line(&self) -> String {
        match (&self.path, self.ok) {
            (Some(p), true) => format!(
                "{} ({}), {}",
                p.display(),
                self.version.as_deref().unwrap_or("not installed yet"),
                self.why
            ),
            _ => format!("nothing: {}", self.why),
        }
    }
}

/// What the wrapper would run for `home`, given `CLAX_BIN` (`clax_bin`) and
/// the release its copy pins (`pin`). Never downloads.
pub fn resolve(home: &Home, clax_bin: Option<&str>, pin: Option<&str>) -> Resolution {
    let res = |path: Option<PathBuf>, version, source, why: String, ok| Resolution {
        path,
        version,
        source,
        why,
        pending: false,
        ok,
    };
    if let Some(b) = clax_bin.filter(|b| !b.is_empty()) {
        let p = PathBuf::from(b);
        return match clax_version(&p) {
            Some(v) => res(Some(p), Some(v), "env", "from CLAX_BIN".into(), true),
            None => res(
                None,
                None,
                "env",
                format!(
                    "CLAX_BIN is set to '{b}', which is not a usable clax binary; unset it, or point it at a clax binary"
                ),
                false,
            ),
        };
    }
    let config = home.root().join(FILE);
    let text = std::fs::read_to_string(&config).unwrap_or_default();
    match wrapper_setting(&text) {
        Some(Ok(b)) => {
            let p = PathBuf::from(&b);
            return match clax_version(&p) {
                Some(v) => res(
                    Some(p),
                    Some(v),
                    "config",
                    format!("from the bin setting in {}", config.display()),
                    true,
                ),
                None => res(
                    None,
                    None,
                    "config",
                    format!(
                        "{} sets bin = \"{b}\", which is not a usable clax binary; run `clax bin set <path>` with a clax binary, or `clax bin clear`",
                        config.display()
                    ),
                    false,
                ),
            };
        }
        Some(Err(line)) => {
            return res(
                None,
                None,
                "config",
                format!(
                    "{} sets bin in a form the plugins do not read: {line}; run `clax bin set <path>` or `clax bin clear`",
                    config.display()
                ),
                false,
            );
        }
        None => {}
    }
    let Some(pin) = pin else {
        return res(
            None,
            None,
            "none",
            "the plugin pins no Clax release, and neither CLAX_BIN nor the bin setting names a binary; run `clax bin set --this`".into(),
            false,
        );
    };
    let dir = managed_dir(home, pin);
    let bin = dir.join("clax");
    match managed_problem(&dir, pin) {
        None => res(
            Some(bin),
            Some(format!("clax {pin}")),
            "managed",
            format!("the managed install of clax {pin}, the release the plugin pins"),
            true,
        ),
        Some(problem) => Resolution {
            path: Some(bin),
            version: None,
            source: "managed",
            why: format!(
                "the managed install of clax {pin}, the release the plugin pins: {problem}; the plugin's MCP server downloads and installs it when it next starts"
            ),
            pending: true,
            ok: true,
        },
    }
}

/// config.toml's text with every top-level `bin` line removed, and with
/// `line` first when given. Refuses a file that does not parse, and an edit
/// whose result does not hold exactly the wanted `bin`.
fn edited(path: &Path, text: &str, line: Option<(&str, &str)>) -> anyhow::Result<String> {
    let parse = |t: &str| t.parse::<toml::Table>();
    if let Err(e) = parse(text) {
        anyhow::bail!(
            "{}: {e}; fix it before changing the bin setting",
            path.display()
        );
    }
    let mut out = String::new();
    if let Some((l, _)) = line {
        out.push_str(l);
        out.push('\n');
    }
    let mut in_tables = false;
    for l in text.split_inclusive('\n') {
        in_tables = in_tables || starts_table(l);
        if !in_tables && assigns_bin(l) {
            continue;
        }
        out.push_str(l);
    }
    let got = parse(&out).ok().map(|t| t.get("bin").cloned());
    let want = line.map(|(_, p)| toml::Value::String(p.to_string()));
    if got != Some(want) {
        anyhow::bail!(
            "{} sets bin in a form `clax bin` cannot rewrite (a value over several lines?); edit or remove that line by hand",
            path.display()
        );
    }
    Ok(out)
}

/// Writes `text` to `path` as `PUT /api/settings` does
/// ([`clax_core::config::settings::write_file`]): one rename, the old
/// mode kept (0600 for a new file), through a symbolic link.
fn write_atomically(path: &Path, text: &str) -> anyhow::Result<()> {
    clax_core::config::settings::write_file(path, text).map_err(|e| anyhow::anyhow!("{e}"))
}

/// Sets the `bin` setting to `path`, which must be absolute, writable as
/// [`bin_line`] ([`bin_path_ok`]) and a usable clax. Returns its version line.
pub fn set(home: &Home, path: &Path) -> anyhow::Result<String> {
    let Some(s) = path.to_str() else {
        anyhow::bail!(
            "{} is not valid UTF-8, so it cannot be the bin setting",
            path.display()
        );
    };
    if !s.starts_with('/') {
        anyhow::bail!("{s} is not an absolute path; give the absolute path of a clax binary");
    }
    if !bin_path_ok(s) {
        anyhow::bail!(
            "{s} holds a quote, backslash or control character, which the plugins cannot read from config.toml; use a path without them, or set CLAX_BIN"
        );
    }
    let Some(version) = clax_version(path) else {
        anyhow::bail!("{s} is not a usable clax binary (its --version does not name clax)");
    };
    home.ensure_dirs()?;
    let config = home.root().join(FILE);
    let text = match std::fs::read_to_string(&config) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => anyhow::bail!("{}: {e}", config.display()),
    };
    let out = edited(&config, &text, Some((&bin_line(s), s)))?;
    write_atomically(&config, &out)?;
    Ok(version)
}

/// Removes the `bin` setting. True when there was one.
pub fn clear(home: &Home) -> anyhow::Result<bool> {
    let config = home.root().join(FILE);
    let text = match std::fs::read_to_string(&config) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => anyhow::bail!("{}: {e}", config.display()),
    };
    let out = edited(&config, &text, None)?;
    if out == text {
        return Ok(false);
    }
    write_atomically(&config, &out)?;
    Ok(true)
}

/// The path the `bin` setting names, as the wrapper reads it.
pub fn current(home: &Home) -> Option<String> {
    let text = std::fs::read_to_string(home.root().join(FILE)).ok()?;
    wrapper_setting(&text)?.ok()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn fake_clax(dir: &Path, line: &str) -> PathBuf {
        clax_fake_exe::install(&dir.join("clax"), &format!("#!/bin/sh\necho '{line}'\n"))
    }

    fn home(t: &tempfile::TempDir) -> Home {
        Home::at(t.path().join("ch"))
    }

    #[test]
    fn the_pin_is_read_from_the_wrapper() {
        assert_eq!(pinned_version("a\nPINNED_VERSION=\"\"\n"), None);
        assert_eq!(
            pinned_version("a\nPINNED_VERSION=\"0.3.0\"\n").as_deref(),
            Some("0.3.0")
        );
        assert_eq!(pinned_version("nothing"), None);
        // The wrapper this binary carries has the line.
        assert!(
            launcher()
                .lines()
                .any(|l| l.starts_with("PINNED_VERSION=\""))
        );
    }

    #[test]
    fn the_wrapper_reads_only_the_one_line_form_before_the_tables() {
        assert_eq!(
            wrapper_setting("# c\nbin = \"/a/clax\"\n[serve]\nport = 1\n"),
            Some(Ok("/a/clax".into()))
        );
        assert_eq!(wrapper_setting("[serve]\nbin = \"/a/clax\"\n"), None);
        assert_eq!(wrapper_setting("binary = 1\n"), None);
        for bad in [
            "bin='/a'\n",
            "bin=\"/a\"\n",
            "bin = \"a\"\n",
            "\"bin\" = \"/a\"\n",
            "bin = \"/a\" # x\n",
            "  bin = \"/a\"\n",
        ] {
            assert!(matches!(wrapper_setting(bad), Some(Err(_))), "{bad}");
        }
        assert_eq!(
            wrapper_setting("bin = \"/a\"\nbin = \"/b\"\n"),
            Some(Err("bin = \"/a\" (and 1 more)".into()))
        );
    }

    #[test]
    fn set_makes_a_new_config_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let me = fake_clax(&t.path().join("me"), "clax 9.9.9");
        set(&h, &me).unwrap();
        let mode = std::fs::metadata(h.root().join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn set_writes_the_line_first_and_keeps_the_rest_and_clear_removes_it() {
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let me = fake_clax(&t.path().join("me"), "clax 9.9.9");
        h.ensure_dirs().unwrap();
        let config = h.root().join(FILE);
        std::fs::write(&config, "# mine\nbin = \"/old\"\n\n[serve]\nport = 7481\n").unwrap();
        assert_eq!(set(&h, &me).unwrap(), "clax 9.9.9");
        let text = std::fs::read_to_string(&config).unwrap();
        assert_eq!(
            text,
            format!(
                "bin = \"{}\"\n# mine\n\n[serve]\nport = 7481\n",
                me.display()
            )
        );
        assert_eq!(current(&h), Some(me.display().to_string()));
        let c = clax_core::config::HomeConfig::load(h.root()).unwrap();
        assert_eq!(c.bin().unwrap(), Some(me.clone()));
        assert_eq!(c.serve_port().unwrap(), Some(7481));
        assert!(clear(&h).unwrap());
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "# mine\n\n[serve]\nport = 7481\n"
        );
        assert!(!clear(&h).unwrap());
    }

    #[test]
    fn set_creates_the_home_and_refuses_what_the_wrapper_could_not_read() {
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let me = fake_clax(&t.path().join("me"), "clax 9.9.9");
        set(&h, &me).unwrap();
        assert!(h.root().join(FILE).is_file());
        let quoted = fake_clax(&t.path().join("a\"b"), "clax 9.9.9");
        let other = fake_clax(&t.path().join("other"), "other 1.0");
        for (p, why) in [
            (PathBuf::from("rel/clax"), "not an absolute path"),
            (quoted, "quote, backslash or control character"),
            (other, "not a usable clax"),
            (t.path().join("missing"), "not a usable clax"),
        ] {
            let e = set(&h, &p).unwrap_err().to_string();
            assert!(e.contains(why), "{}: {e}", p.display());
        }
        assert_eq!(current(&h), Some(me.display().to_string()));
    }

    #[test]
    fn set_refuses_a_config_that_does_not_parse_or_cannot_be_rewritten() {
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let me = fake_clax(&t.path().join("me"), "clax 9.9.9");
        h.ensure_dirs().unwrap();
        let config = h.root().join(FILE);
        std::fs::write(&config, "[serve\n").unwrap();
        assert!(set(&h, &me).unwrap_err().to_string().contains("fix it"));
        std::fs::write(&config, "bin = \"\"\"\n/x\n\"\"\"\n").unwrap();
        assert!(set(&h, &me).unwrap_err().to_string().contains("by hand"));
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "bin = \"\"\"\n/x\n\"\"\"\n"
        );
    }

    #[test]
    fn resolve_follows_the_wrappers_order() {
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let env = fake_clax(&t.path().join("env"), "clax 1.0.0");
        let cfg = fake_clax(&t.path().join("cfg"), "clax 2.0.0");
        let r = resolve(&h, None, None);
        assert!(
            !r.ok && r.source == "none" && r.why.contains("pins no Clax release"),
            "{r:?}"
        );
        let r = resolve(&h, None, Some("3.0.0"));
        assert!(r.ok && r.pending && r.source == "managed", "{r:?}");
        assert!(r.why.contains("not installed"), "{r:?}");
        set(&h, &cfg).unwrap();
        let r = resolve(&h, None, Some("3.0.0"));
        assert_eq!(
            (r.source, r.path.as_deref(), r.ok),
            ("config", Some(cfg.as_path()), true)
        );
        let r = resolve(&h, Some(env.to_str().unwrap()), Some("3.0.0"));
        assert_eq!(
            (r.source, r.version.as_deref()),
            ("env", Some("clax 1.0.0"))
        );
        let r = resolve(&h, Some("/no/such/clax"), None);
        assert!(
            !r.ok && r.why.contains("CLAX_BIN is set to '/no/such/clax'"),
            "{r:?}"
        );
        std::fs::remove_file(&cfg).unwrap();
        let r = resolve(&h, None, Some("3.0.0"));
        assert!(!r.ok && r.why.contains("not a usable clax binary"), "{r:?}");
    }

    #[test]
    fn a_managed_install_is_valid_only_with_a_matching_record_and_version() {
        let t = tempfile::tempdir().unwrap();
        let h = home(&t);
        let dir = managed_dir(&h, "3.0.0");
        let bin = fake_clax(&dir, "clax 3.0.0");
        assert!(managed_problem(&dir, "3.0.0").unwrap().contains("record"));
        std::fs::write(
            dir.join("clax.sha256"),
            format!("{}\n", sha256_hex(&bin).unwrap()),
        )
        .unwrap();
        assert_eq!(managed_problem(&dir, "3.0.0"), None);
        let r = resolve(&h, None, Some("3.0.0"));
        assert!(
            r.ok && !r.pending && r.path.as_deref() == Some(bin.as_path()),
            "{r:?}"
        );
        assert!(
            managed_problem(&dir, "3.0.1")
                .unwrap()
                .contains("not 'clax 3.0.1'")
        );
        clax_fake_exe::install(&bin, "#!/bin/sh\necho 'clax 3.0.0'\n# changed\n");
        assert!(
            managed_problem(&dir, "3.0.0")
                .unwrap()
                .contains("does not match")
        );
    }

    fn sample_launcher(pin: &str, shas: [&str; 4], extra: &str) -> String {
        format!(
            "#!/usr/bin/env bash\nCLAX_VERSION=\"0.7.1\"\nPINNED_VERSION=\"{pin}\"\nSHA256_AARCH64_APPLE_DARWIN=\"{}\"\nSHA256_X86_64_APPLE_DARWIN=\"{}\"\nSHA256_X86_64_UNKNOWN_LINUX_MUSL=\"{}\"\nSHA256_AARCH64_UNKNOWN_LINUX_MUSL=\"{}\"\necho ok{extra}\n",
            shas[0], shas[1], shas[2], shas[3]
        )
    }

    #[test]
    fn host_wrapper_keeps_matching_pinned_launcher_and_rewrites_unpinned_or_stale() {
        let h1 = "a".repeat(64);
        let h2 = "b".repeat(64);
        let h3 = "c".repeat(64);
        let h4 = "d".repeat(64);
        let pinned = sample_launcher("0.7.1", [&h1, &h2, &h3, &h4], "");
        assert_eq!(host_wrapper(&pinned, "0.7.1"), pinned);

        let unpinned = sample_launcher("", ["", "", "", ""], "");
        let expected_unhashed = sample_launcher("0.7.1", ["", "", "", ""], "");
        assert_eq!(host_wrapper(&unpinned, "0.7.1"), expected_unhashed);
        assert!(!launcher_has_checksums(&expected_unhashed));
        assert!(launcher_has_checksums(&pinned));

        let stale = sample_launcher("0.6.0", [&h1, &h2, &h3, &h4], "");
        assert_eq!(host_wrapper(&stale, "0.7.1"), expected_unhashed);
    }

    #[test]
    fn launcher_matches_host_accepts_unhashed_or_hashed_matching_pin_and_rejects_stale() {
        let h1 = "1".repeat(64);
        let h2 = "2".repeat(64);
        let h3 = "3".repeat(64);
        let h4 = "4".repeat(64);
        let emb_unpinned = sample_launcher("", ["", "", "", ""], "");
        let emb_pinned = sample_launcher("0.7.1", [&h1, &h2, &h3, &h4], "");

        let inst_unhashed = sample_launcher("0.7.1", ["", "", "", ""], "");
        let inst_hashed = sample_launcher(
            "0.7.1",
            [
                &"9".repeat(64),
                &"8".repeat(64),
                &"7".repeat(64),
                &"6".repeat(64),
            ],
            "",
        );
        for emb in [&emb_unpinned, &emb_pinned] {
            assert!(launcher_matches_host(&inst_unhashed, emb, "0.7.1"));
            assert!(launcher_matches_host(&inst_hashed, emb, "0.7.1"));
            // Previous release, empty pin, partial/malformed hashes, or edited body fail.
            assert!(!launcher_matches_host(
                &sample_launcher("0.6.0", [&h1, &h2, &h3, &h4], ""),
                emb,
                "0.7.1"
            ));
            assert!(!launcher_matches_host(
                &sample_launcher("", ["", "", "", ""], ""),
                emb,
                "0.7.1"
            ));
            assert!(!launcher_matches_host(
                &sample_launcher("0.7.1", [&h1, "", &h3, &h4], ""),
                emb,
                "0.7.1"
            ));
            assert!(!launcher_matches_host(
                &sample_launcher("0.7.1", ["not-hex", &h2, &h3, &h4], ""),
                emb,
                "0.7.1"
            ));
            assert!(!launcher_matches_host(
                &sample_launcher("0.7.1", ["", "", "", ""], " # edited"),
                emb,
                "0.7.1"
            ));
        }
    }

    #[test]
    fn check_plugin_launcher_accepts_marketplace_pinned_and_unpinned_init_and_rejects_stale() {
        let h1 = "a".repeat(64);
        let h2 = "b".repeat(64);
        let h3 = "c".repeat(64);
        let h4 = "d".repeat(64);
        let emb_release = sample_launcher("", ["", "", "", ""], "");
        let emb_main = sample_launcher("0.7.1", [&h1, &h2, &h3, &h4], "");

        let marketplace = sample_launcher(
            "0.7.1",
            [
                &"0".repeat(64),
                &"1".repeat(64),
                &"2".repeat(64),
                &"3".repeat(64),
            ],
            "",
        );
        let unpinned_init = sample_launcher("", ["", "", "", ""], "");
        let stale = sample_launcher("0.6.0", [&h1, &h2, &h3, &h4], "");
        let missing_sha = sample_launcher("0.7.1", [&h1, "", &h3, &h4], "");
        let stray_sha = sample_launcher("", [&h1, "", "", ""], "");
        let edited_body = sample_launcher("0.7.1", [&h1, &h2, &h3, &h4], "\necho extra");

        for emb in [&emb_release, &emb_main] {
            assert_eq!(check_plugin_launcher(&marketplace, emb, "0.7.1"), Ok(()));
            assert_eq!(check_plugin_launcher(&unpinned_init, emb, "0.7.1"), Ok(()));
            assert!(
                check_plugin_launcher(&stale, emb, "0.7.1")
                    .unwrap_err()
                    .contains("pins 0.6.0, not 0.7.1")
            );
            assert!(
                check_plugin_launcher(&missing_sha, emb, "0.7.1")
                    .unwrap_err()
                    .contains("without valid SHA256 checksums")
            );
            assert!(
                check_plugin_launcher(&stray_sha, emb, "0.7.1")
                    .unwrap_err()
                    .contains("stray SHA256")
            );
            assert!(
                check_plugin_launcher(&edited_body, emb, "0.7.1")
                    .unwrap_err()
                    .contains("ensure-clax.sh differs")
            );
        }
    }
}
