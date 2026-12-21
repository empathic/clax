//! `clax doctor --agent <harness>`: one check per layer between a harness
//! and the daemon, so a partly working plugin says which layer failed.
//!
//! - `binary`: this `clax`, and the one the plugins run and why: `$CLAX_BIN`,
//!   else the `bin` setting in config.toml, else the managed install of the
//!   release the installed plugin pins ([`crate::plugin_bin::resolve`]).
//! - `upgrade`: a failed upgrade that keeps the daemon at an older version.
//! - `plugin`: the harness's installed copy of the plugin, and whether its
//!   manifest version and launcher match this binary.
//! - `skill`: the installed `clax` skill's stated version and tool count, and
//!   whether each of the plugin's skills is the one this binary carries.
//! - Pi only: `double_load`, each settings entry that loads the Clax
//!   package when there is more than one; Pi does not start with two.
//! - `mcp`: whether the daemon has a live session of the harness.
//! - `hooks`: the harness's latest lines in `logs/hooks.log`.
//! - `feedback`: each live session's watches and push state.
//! - Grok Build only: `grok`, the installed Grok's version, and
//!   `claude_copy`, whether the Claude Code plugin has stood down in a Grok
//!   session.
//! - Antigravity only, after `feedback`: `antigravity`, the installed
//!   `agy`'s version; `antigravity_permissions`, whether Antigravity's
//!   settings approve the Clax tools; `antigravity_sessions`, each live
//!   session the shim registered without a conversation ID; and
//!   `claude_copy`, whether the Claude Code plugin has stood down in an
//!   Antigravity session and is still installed there.
//! - `channel` (Claude Code): whether the installed plugin declares the Clax
//!   channel, and how the latest session was launched.

use super::doctor::warn;
use crate::antigravity_permissions::{self, SETUP_COMMAND, settings_path};
use crate::client::Client;
use clax_core::Home;
use clax_core::antigravity::{MIN_AGY, PERMISSION_RULE, PLUGIN as ANTIGRAVITY_PLUGIN};
use clax_core::embedded::FileTree;
use clax_mcp::{ClaxTools, plugin};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A harness whose integration `doctor --agent` checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum DoctorAgent {
    Claude,
    Codex,
    Grok,
    Antigravity,
    Opencode,
    Pi,
}

/// How many hooks.log lines the `hooks` check shows.
const HOOK_LINES: usize = 5;
/// The Pi package's name, which identifies it among Pi's installed packages.
const PI_PACKAGE: &str = "@empathic/clax-pi";
use crate::plugin_bin::{Resolution, launcher, version_line};

impl DoctorAgent {
    /// The session `harness` name.
    pub fn harness(self) -> &'static str {
        match self {
            DoctorAgent::Claude => "claude",
            DoctorAgent::Codex => "codex",
            DoctorAgent::Grok => "grok",
            DoctorAgent::Antigravity => clax_core::antigravity::HARNESS,
            DoctorAgent::Opencode => "opencode",
            DoctorAgent::Pi => "pi",
        }
    }

    fn display(self) -> &'static str {
        match self {
            DoctorAgent::Claude => "Claude Code",
            DoctorAgent::Codex => "Codex",
            DoctorAgent::Grok => "Grok Build",
            DoctorAgent::Antigravity => "Antigravity",
            DoctorAgent::Opencode => "opencode",
            DoctorAgent::Pi => "Pi",
        }
    }

    fn reinstall(self) -> &'static str {
        match self {
            DoctorAgent::Claude => {
                "reinstall with `/plugin uninstall clax@clax`, then `/plugin install clax@clax`"
            }
            DoctorAgent::Codex => "reinstall with `codex plugin add clax@clax`",
            DoctorAgent::Grok => "reinstall with `clax init --agent grok`",
            DoctorAgent::Antigravity => "reinstall with `clax init --agent antigravity`",
            DoctorAgent::Opencode => "reinstall with `clax init --agent opencode`",
            DoctorAgent::Pi => {
                "reinstall with `pi install npm:@empathic/clax-pi`, or `clax init` for the copy built into this clax"
            }
        }
    }

    /// The plugin's directory under `plugins/`, in the repository and in
    /// the plugin tree this binary carries.
    fn plugin_dir(self) -> &'static str {
        match self {
            DoctorAgent::Claude => "claude-code",
            DoctorAgent::Codex => "clax",
            DoctorAgent::Grok => "clax-grok",
            DoctorAgent::Antigravity => "clax-antigravity",
            DoctorAgent::Opencode => "opencode",
            DoctorAgent::Pi => "pi",
        }
    }
}

/// Where each harness keeps its configuration.
pub struct Dirs {
    /// `$HOME`.
    pub home: PathBuf,
    /// `$CODEX_HOME`, else `~/.codex`.
    pub codex_home: PathBuf,
    /// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub claude_dir: PathBuf,
    /// `$PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
    pub pi_dir: PathBuf,
    /// `$GROK_HOME`, else `~/.grok`.
    pub grok_home: PathBuf,
    /// The directory holding Antigravity's `.gemini`: `$HOME`.
    pub antigravity_root: PathBuf,
    /// opencode's global configuration directory, where it finds global
    /// plugins: `$OPENCODE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/opencode`,
    /// else `~/.config/opencode`.
    pub opencode_config: PathBuf,
}

impl Dirs {
    /// The directories from the environment lookup `env`; `None` without `HOME`.
    /// Empty variables count as unset. Each directory is absolute: a leading
    /// `~` or `~/` is expanded against `HOME`, and a relative value is taken
    /// relative to `HOME`, where `clax init` runs the harness CLIs.
    /// `~user/` is not supported: a value starting with it is taken relative
    /// to `HOME`.
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Option<Dirs> {
        let raw = |k: &str| env(k).filter(|v| !v.is_empty());
        let home = PathBuf::from(raw("HOME")?);
        let var = |k: &str| {
            raw(k).map(|v| {
                if v == "~" {
                    home.clone()
                } else if let Some(rest) = v.strip_prefix("~/") {
                    home.join(rest)
                } else {
                    home.join(v)
                }
            })
        };
        Some(Dirs {
            codex_home: var("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            claude_dir: var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
            pi_dir: var("PI_CODING_AGENT_DIR").unwrap_or_else(|| home.join(".pi/agent")),
            grok_home: var("GROK_HOME").unwrap_or_else(|| home.join(".grok")),
            antigravity_root: home.clone(),
            opencode_config: var("OPENCODE_CONFIG_DIR")
                .or_else(|| var("XDG_CONFIG_HOME").map(|d| d.join("opencode")))
                .unwrap_or_else(|| home.join(".config/opencode")),
            home,
        })
    }
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Value {
    json!({"name": name, "ok": ok, "detail": detail.into()})
}

/// The subdirectories of `dir`, or none when it cannot be read.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

/// `<base>/*/clax/*` holding `manifest`: a harness's plugin cache copies.
fn cached_copies(base: &Path, manifest: &str) -> Vec<PathBuf> {
    subdirs(base)
        .iter()
        .flat_map(|market| subdirs(&market.join("clax")))
        .filter(|root| root.join(manifest).is_file())
        .collect()
}

/// Every string value under a key named `installPath`, anywhere in `v`.
fn install_paths(v: &Value, out: &mut Vec<PathBuf>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                match (k.as_str(), v) {
                    ("installPath", Value::String(s)) => out.push(PathBuf::from(s)),
                    _ => install_paths(v, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| install_paths(v, out)),
        _ => {}
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The installed plugin roots for `agent`, newest version first.
///
/// - Codex: `<codex home>/plugins/cache/*/clax/<version>/`.
/// - Claude Code: the `installPath`s of `clax@*` entries in
///   `<claude dir>/plugins/installed_plugins.json`, then
///   `<claude dir>/plugins/cache/*/clax/<version>/`.
/// - Pi: the packages in `<pi dir>/settings.json` whose `package.json` names
///   the Clax Pi package ([`pi_found`] adds the project's settings and
///   `pi list`).
/// - Grok Build: directories under `<grok home>` holding a
///   `.grok-plugin/plugin.json` that names clax-grok ([`grok_plugin_copies`]).
/// - Antigravity: `<antigravity root>/.gemini/config/plugins/clax-antigravity/`,
///   where `agy plugin install` puts it.
/// - opencode: `<opencode config>/plugins/clax/`, where `clax init` puts it
///   ([`opencode_plugin_dir`]).
pub fn plugin_roots(agent: DoctorAgent, dirs: &Dirs) -> Vec<PathBuf> {
    let mut roots = match agent {
        DoctorAgent::Codex => cached_copies(
            &dirs.codex_home.join("plugins/cache"),
            ".codex-plugin/plugin.json",
        ),
        DoctorAgent::Claude => {
            let mut out = vec![];
            if let Some(Value::Object(plugins)) =
                read_json(&dirs.claude_dir.join("plugins/installed_plugins.json"))
                    .map(|v| v["plugins"].clone())
            {
                for (name, entry) in &plugins {
                    if name.starts_with("clax@") {
                        install_paths(entry, &mut out);
                    }
                }
            }
            out.retain(|p| p.join(".claude-plugin/plugin.json").is_file());
            for p in cached_copies(
                &dirs.claude_dir.join("plugins/cache"),
                ".claude-plugin/plugin.json",
            ) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            out
        }
        DoctorAgent::Pi => {
            let probe = PiProbe {
                project: None,
                list: Err("not run".into()),
            };
            pi_found(dirs, &probe).roots()
        }
        DoctorAgent::Grok => grok_plugin_copies(&dirs.grok_home),
        DoctorAgent::Antigravity => {
            let root = antigravity_plugins(dirs).join(ANTIGRAVITY_PLUGIN);
            if root.is_dir() { vec![root] } else { vec![] }
        }
        DoctorAgent::Opencode => {
            let root = opencode_plugin_dir(dirs);
            if root.is_dir() { vec![root] } else { vec![] }
        }
    };
    sort_newest_first(&mut roots);
    roots
}

/// `roots` ordered by manifest version, newest first.
fn sort_newest_first(roots: &mut [PathBuf]) {
    let version =
        |p: &PathBuf| plugin::manifest_version(p).and_then(|v| semver::Version::parse(&v).ok());
    roots.sort_by_key(|p| std::cmp::Reverse(version(p)));
}

/// Which Pi settings file lists a package: `<pi dir>/settings.json` (user)
/// or `<project>/.pi/settings.json` (project).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiScope {
    User,
    Project,
}

impl PiScope {
    fn name(self) -> &'static str {
        match self {
            PiScope::User => "user",
            PiScope::Project => "project",
        }
    }
}

/// A package source as Pi parses it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PiSource {
    Npm { name: String },
    Git { host: String, path: String },
    Local(String),
}

/// `source` as Pi parses a package source: `npm:<name>[@<version>]`; a git
/// source, keeping only the host and the path without `.git`; anything else
/// is a local path. A git source is `git:` followed by any form below, or
/// an `http(s)://`, `ssh://` or `git://` URL. The forms are a URL,
/// `git@<host>:<path>`, `<host>/<path>`, a `github:`, `gitlab:` or
/// `bitbucket:` shorthand, and GitHub's `<user>/<repo>`, each with an
/// optional `@<ref>` or `#<ref>`.
pub(super) fn parse_pi_source(source: &str) -> PiSource {
    let s = source.trim();
    if let Some(spec) = s.strip_prefix("npm:") {
        let spec = spec.trim();
        let name = match spec.strip_prefix('@') {
            Some(rest) => rest.find('@').map_or(spec, |i| &spec[..i + 1]),
            None => spec.split('@').next().unwrap_or(spec),
        };
        return PiSource::Npm { name: name.into() };
    }
    let local = || PiSource::Local(s.to_string());
    let url = match s.strip_prefix("git:") {
        Some(rest) => rest.trim(),
        None => {
            let scheme = s.split_once("://").map(|(p, _)| p.to_ascii_lowercase());
            if !matches!(scheme.as_deref(), Some("http" | "https" | "ssh" | "git")) {
                return local();
            }
            s
        }
    };
    let url = url.split('#').next().unwrap_or(url);
    let hosted = [
        ("github:", "github.com"),
        ("gitlab:", "gitlab.com"),
        ("bitbucket:", "bitbucket.org"),
    ];
    let (host, path) = if let Some(rest) = url.strip_prefix("git@")
        && let Some((host, path)) = rest.split_once(':')
        && !url.contains("://")
    {
        (host.to_string(), path)
    } else if let Some((host, path)) = hosted
        .iter()
        .find_map(|(p, h)| url.strip_prefix(p).map(|rest| (*h, rest)))
    {
        (host.to_string(), path)
    } else if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        (host.to_ascii_lowercase(), path)
    } else {
        match url.split_once('/') {
            Some((host, path)) if host.contains('.') || host == "localhost" => {
                (host.to_string(), path)
            }
            // `git:<user>/<repo>` is GitHub shorthand.
            _ => ("github.com".to_string(), url),
        }
    };
    let path = path.split('@').next().unwrap_or(path);
    let path = path.trim_start_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    if host.is_empty() || parts.len() < 2 || parts.iter().any(|p| p.is_empty() || *p == "..") {
        return local();
    }
    PiSource::Git {
        host,
        path: path.to_string(),
    }
}

/// Where Pi installs or finds `source` listed in the settings file of
/// `scope`, whose directory is `base` (the Pi directory, or
/// `<project>/.pi`). These are the paths of Pi 1.5.2's package manager
/// (`dist/core/package-manager.js`). An npm package in user scope that is
/// missing here may sit in the global npm root, which only `pi list`
/// reports.
pub(super) fn pi_source_root(source: &str, base: &Path, home: &Path) -> PathBuf {
    match parse_pi_source(source) {
        PiSource::Npm { name } => base.join("npm/node_modules").join(name),
        PiSource::Git { host, path } => base.join("git").join(host).join(path),
        PiSource::Local(p) => super::init::stored_path(&p, base, home),
    }
}

pub(super) fn is_clax_pi_package(root: &Path) -> bool {
    read_json(&root.join("package.json")).is_some_and(|m| m["name"] == PI_PACKAGE)
}

/// How Pi 1.5.2 identifies the package that `source` names and that
/// resolves to `root`, when it deduplicates packages: an npm package by
/// name, a git package by host and path, a local package by its path.
pub(super) fn pi_identity(source: &str, root: &Path) -> String {
    match parse_pi_source(source) {
        PiSource::Npm { name } => format!("npm:{name}"),
        PiSource::Git { host, path } => format!("git:{host}/{path}"),
        PiSource::Local(_) => format!("local:{}", root.display()),
    }
}

/// One package `pi list` prints: its source as the settings file lists it,
/// the settings file's scope, and the path Pi resolved it to (none for a
/// package that is not installed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiListed {
    pub source: String,
    pub scope: PiScope,
    pub path: Option<PathBuf>,
}

/// `text` without ANSI escape sequences.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// The packages in the output of `pi list`: under a `User packages:` or
/// `Project packages:` heading, each source on a line indented two spaces
/// (with ` (filtered)` after it when its entry is an object), and the path
/// it is installed at on the next line, indented four spaces.
pub fn parse_pi_list(text: &str) -> Vec<PiListed> {
    let mut out: Vec<PiListed> = Vec::new();
    let mut scope = None;
    for line in strip_ansi(text).lines() {
        match line.trim_end() {
            "User packages:" => scope = Some(PiScope::User),
            "Project packages:" => scope = Some(PiScope::Project),
            l => {
                let Some(scope) = scope else { continue };
                if let Some(path) = l.strip_prefix("    ")
                    && !path.starts_with(' ')
                    && !path.is_empty()
                {
                    if let Some(last) = out.last_mut()
                        && last.path.is_none()
                    {
                        last.path = Some(PathBuf::from(path));
                    }
                } else if let Some(source) = l.strip_prefix("  ")
                    && !source.starts_with(' ')
                    && !source.is_empty()
                {
                    out.push(PiListed {
                        source: source.strip_suffix(" (filtered)").unwrap_or(source).into(),
                        scope,
                        path: None,
                    });
                }
            }
        }
    }
    out
}

/// What doctor learns about Pi outside its settings files: the project
/// directory Pi would run in (its `.pi/settings.json` lists project
/// packages), and the output of `pi list`, or why it did not run.
pub struct PiProbe {
    pub project: Option<PathBuf>,
    pub list: Result<String, String>,
}

/// How long `pi list` may run before doctor kills it.
const PI_LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

impl PiProbe {
    /// The current directory, and `pi list --no-approve` run there.
    /// `--no-approve` keeps Pi from applying the project's
    /// `.pi/settings.json`, which can set the command Pi runs for npm
    /// lookups (`npmCommand`). Doctor reads that file itself instead.
    pub fn run() -> PiProbe {
        let path = std::env::var_os("PATH").unwrap_or_default();
        PiProbe {
            project: std::env::current_dir().ok(),
            list: match on_path(&path, "pi") {
                None => Err("pi is not on PATH".into()),
                Some(pi) => run_pi_list(&pi),
            },
        }
    }
}

fn run_pi_list(pi: &Path) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let child = Command::new(pi)
        .args(["list", "--no-approve"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{} could not start: {e}", pi.display()))?;
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(PI_LIST_TIMEOUT) {
        Ok(Ok(out)) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into()),
        Ok(Ok(out)) => Err(format!("it exited with {}", out.status)),
        Ok(Err(e)) => Err(format!("it failed: {e}")),
        Err(_) => {
            let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
            Err(format!(
                "it ran longer than {}s and was stopped",
                PI_LIST_TIMEOUT.as_secs()
            ))
        }
    }
}

/// An installed copy of the Clax Pi package: the settings entry that leads
/// to it, and which of the two ways found it.
#[derive(Clone, Debug)]
pub struct PiPackage {
    pub source: String,
    pub scope: PiScope,
    pub root: PathBuf,
    pub by_settings: bool,
    pub by_list: bool,
}

/// The Clax Pi packages doctor found, and how it looked.
pub struct PiFound {
    pub packages: Vec<PiPackage>,
    /// The settings files read, user first.
    pub settings: Vec<PathBuf>,
    /// Why `pi list` did not run, when it did not.
    pub list_error: Option<String>,
}

impl PiFound {
    /// Each package root once, in the order found.
    pub fn roots(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for p in &self.packages {
            if !out.contains(&p.root) {
                out.push(p.root.clone());
            }
        }
        out
    }
}

/// The package sources the Pi settings file `settings` lists, as written:
/// a string entry, or an object entry's `source`. Empty when the file is
/// missing or unreadable.
pub(super) fn pi_sources(settings: &Path) -> Vec<String> {
    read_json(settings).unwrap_or_default()["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().or_else(|| p["source"].as_str()))
        .map(str::to_string)
        .collect()
}

/// The Clax Pi packages the settings files lead to: `<pi dir>/settings.json`
/// and, with a `project`, `<project>/.pi/settings.json`, each source
/// resolved by [`pi_source_root`].
fn pi_settings_packages(dirs: &Dirs, project: Option<&Path>) -> (Vec<PiPackage>, Vec<PathBuf>) {
    let mut files = vec![(PiScope::User, dirs.pi_dir.clone())];
    if let Some(p) = project {
        files.push((PiScope::Project, p.join(".pi")));
    }
    let mut out = Vec::new();
    for (scope, base) in &files {
        for source in pi_sources(&base.join("settings.json")) {
            let root = pi_source_root(&source, base, &dirs.home);
            if is_clax_pi_package(&root) {
                out.push(PiPackage {
                    source,
                    scope: *scope,
                    root,
                    by_settings: true,
                    by_list: false,
                });
            }
        }
    }
    let files = files
        .into_iter()
        .map(|(_, b)| b.join("settings.json"))
        .collect();
    (out, files)
}

/// The Clax Pi packages found both ways: by the settings files, and in the
/// output of `pi list` when it ran. A root both find is listed once.
pub fn pi_found(dirs: &Dirs, probe: &PiProbe) -> PiFound {
    let (mut packages, settings) = pi_settings_packages(dirs, probe.project.as_deref());
    let list_error = match &probe.list {
        Err(e) => Some(e.clone()),
        Ok(text) => {
            for l in parse_pi_list(text) {
                let Some(root) = l.path.filter(|p| is_clax_pi_package(p)) else {
                    continue;
                };
                match packages.iter_mut().find(|p| p.root == root) {
                    Some(p) => p.by_list = true,
                    None => packages.push(PiPackage {
                        source: l.source,
                        scope: l.scope,
                        root,
                        by_settings: false,
                        by_list: true,
                    }),
                }
            }
            None
        }
    };
    PiFound {
        packages,
        settings,
        list_error,
    }
}

/// `double_load` (Pi only): each package Pi loads as the Clax package, when
/// there is more than one. Pi 1.5.2 then reports each tool of a later copy
/// as a conflict and exits at startup. Entries Pi counts as one package (a
/// project entry with the identity of a user entry replaces it) count once.
/// The detail names each entry and the command that removes it.
///
/// Failed when two of the entries are user entries. Not failed when the
/// second copy is a project entry: Pi loads that one only in a project it
/// trusts, and doctor does not read Pi's trust decisions.
pub fn pi_double_load_check(found: &PiFound) -> Value {
    let mut entries: Vec<(String, &PiPackage)> = Vec::new();
    for p in &found.packages {
        let id = pi_identity(&p.source, &p.root);
        match entries.iter_mut().find(|(e, _)| *e == id) {
            Some(e) if p.scope == PiScope::Project => e.1 = p,
            Some(_) => {}
            None => entries.push((id, p)),
        }
    }
    let entries: Vec<&PiPackage> = entries.into_iter().map(|(_, p)| p).collect();
    if entries.len() < 2 {
        return check("double_load", true, "Pi loads one copy of the Clax package");
    }
    let lines: Vec<String> = entries
        .iter()
        .map(|p| {
            let (scope, local) = match p.scope {
                PiScope::User => ("user", ""),
                PiScope::Project => ("project, loaded when Pi trusts the project", "-l "),
            };
            format!("{} ({scope}): `pi remove {local}{}`", p.source, p.source)
        })
        .collect();
    let user = entries.iter().filter(|p| p.scope == PiScope::User).count();
    check(
        "double_load",
        user < 2,
        format!(
            "Pi finds {} copies of the Clax package, reports each tool of a later copy as a conflict and does not start{}. Remove all but one:\n{}",
            entries.len(),
            if user < 2 {
                " in a project it trusts"
            } else {
                ""
            },
            lines.join("\n")
        ),
    )
}

/// `plugin` for Pi: the newest Clax package `found`, checked as
/// [`plugin_check`] checks a plugin copy. The detail adds how the packages
/// were found, and each root only one of the two ways found; that
/// disagreement alone does not fail the check. A project package that
/// `pi list` does not show is no disagreement: `pi list --no-approve`
/// shows user packages only.
pub fn pi_plugin_check(found: &PiFound, binary_version: &str) -> (Value, Option<PathBuf>) {
    let mut lines = Vec::new();
    if let Some(e) = &found.list_error {
        lines.push(format!(
            "`pi list` did not run ({e}); the packages were found from the settings files alone"
        ));
    } else {
        for p in &found.packages {
            if !p.by_settings {
                lines.push(format!(
                    "note: `pi list` shows {}, which the settings files do not lead to",
                    p.root.display()
                ));
            } else if !p.by_list && p.scope == PiScope::User {
                lines.push(format!(
                    "note: the settings files lead to {}, which `pi list` does not show",
                    p.root.display()
                ));
            }
        }
    }
    let mut roots = found.roots();
    sort_newest_first(&mut roots);
    let (mut c, root) = match roots.into_iter().next() {
        None => (
            check(
                "plugin",
                false,
                format!(
                    "no installed Pi plugin found in {}; install it with {}",
                    found
                        .settings
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" or "),
                    install_hint(DoctorAgent::Pi)
                ),
            ),
            None,
        ),
        Some(root) => {
            for p in found.packages.iter().filter(|p| p.root == root) {
                lines.insert(
                    0,
                    format!("listed as {} in the {} settings", p.source, p.scope.name()),
                );
            }
            (
                root_check(DoctorAgent::Pi, &root, binary_version),
                Some(root),
            )
        }
    };
    if !lines.is_empty() {
        let detail = format!(
            "{}\n{}",
            c["detail"].as_str().unwrap_or_default(),
            lines.join("\n")
        );
        c["detail"] = Value::String(detail);
    }
    (c, root)
}

/// Directories under `grok_home`, at most five levels down and never inside
/// `sessions` or `logs`, whose `.grok-plugin/plugin.json` names clax-grok.
/// Grok's install layout is not documented, so this does not assume one.
fn grok_plugin_copies(grok_home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(grok_home.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        if read_json(&d.join(".grok-plugin/plugin.json")).is_some_and(|m| m["name"] == "clax-grok")
        {
            out.push(d);
            continue;
        }
        if depth == 5 {
            continue;
        }
        for e in std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
        {
            let name = e.file_name();
            if e.file_type().is_ok_and(|t| t.is_dir()) && name != "sessions" && name != "logs" {
                stack.push((e.path(), depth + 1));
            }
        }
    }
    out
}

/// `<antigravity root>/.gemini/config/plugins`.
fn antigravity_plugins(dirs: &Dirs) -> PathBuf {
    dirs.antigravity_root.join(".gemini/config/plugins")
}

/// Where `clax init` installs the opencode plugin: `<opencode
/// config>/plugins/clax`, a directory opencode loads global plugins from.
pub fn opencode_plugin_dir(dirs: &Dirs) -> PathBuf {
    dirs.opencode_config.join("plugins/clax")
}

fn where_installed(agent: DoctorAgent, dirs: &Dirs) -> String {
    match agent {
        DoctorAgent::Codex => dirs.codex_home.join("plugins/cache").display().to_string(),
        DoctorAgent::Claude => dirs.claude_dir.join("plugins").display().to_string(),
        DoctorAgent::Grok => dirs.grok_home.display().to_string(),
        DoctorAgent::Antigravity => antigravity_plugins(dirs).display().to_string(),
        DoctorAgent::Opencode => dirs.opencode_config.join("plugins").display().to_string(),
        DoctorAgent::Pi => dirs.pi_dir.join("settings.json").display().to_string(),
    }
}

/// `binary`: this executable and its version, and what the plugins'
/// wrapper runs (`r`, resolved with the release `pin` names) and why;
/// failed when the wrapper would run nothing.
pub fn binary_check(exe: &Path, version: &str, r: &Resolution, pin: Option<&str>) -> Value {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut lines = vec![
        format!("this clax: {} (clax {version})", exe.display()),
        format!("the plugins run: {}", r.line()),
        format!("the release the plugin pins: {}", pin.unwrap_or("none")),
    ];
    if r.ok
        && let Some(p) = &r.path
        && !r.pending
        && canon(p) != canon(exe)
        && r.version.as_deref() != Some(&format!("clax {version}"))
    {
        lines.push(format!(
            "note: the plugins run {}, not this clax {version}; `clax bin set --this` makes them run this one",
            r.version.as_deref().unwrap_or("another version")
        ));
    }
    check("binary", r.ok, lines.join("\n"))
}

/// `upgrade`: no failed upgrade keeps the running daemon (of version
/// `daemon_version`, when one runs) at an older version; failed, with the
/// failure, its reason, when the hold ends and what to do, when one does.
pub fn upgrade_check(home: &Home, daemon_version: Option<&str>) -> Value {
    let hold = daemon_version.and_then(|v| Some((v, crate::client::upgrade_hold_for(home, v)?)));
    match hold {
        None => check(
            "upgrade",
            true,
            "no failed upgrade is holding the daemon back",
        ),
        Some((kept, h)) => check(
            "upgrade",
            false,
            format!("{}\nwhy: {}", h.line(home, kept), h.reason),
        ),
    }
}

/// `plugin`: the newest installed copy of the harness's plugin; failed when
/// none is found, or when its manifest version or its launcher differs from
/// this binary's (a stale copy).
pub fn plugin_check(
    agent: DoctorAgent,
    dirs: &Dirs,
    binary_version: &str,
) -> (Value, Option<PathBuf>) {
    let Some(root) = plugin_roots(agent, dirs).into_iter().next() else {
        return (
            check(
                "plugin",
                false,
                format!(
                    "no installed {} plugin found in {}; install it with {}",
                    agent.display(),
                    where_installed(agent, dirs),
                    install_hint(agent)
                ),
            ),
            None,
        );
    };
    (root_check(agent, &root, binary_version), Some(root))
}

/// How to install the harness's plugin.
fn install_hint(agent: DoctorAgent) -> &'static str {
    match agent {
        DoctorAgent::Codex => {
            "`codex plugin marketplace add <checkout>`, then `codex plugin add clax@clax`"
        }
        DoctorAgent::Claude => {
            "`/plugin marketplace add <checkout>`, then `/plugin install clax@clax`"
        }
        DoctorAgent::Grok => "`clax init --agent grok`",
        DoctorAgent::Antigravity => "`clax init --agent antigravity`",
        DoctorAgent::Opencode => "`clax init --agent opencode`",
        DoctorAgent::Pi => {
            "`pi install npm:@empathic/clax-pi`, or `clax init` for the copy built into this clax"
        }
    }
}

/// `plugin` for the installed copy at `root`: failed when its manifest
/// version or its launcher differs from this binary's (a stale copy).
fn root_check(agent: DoctorAgent, root: &Path, binary_version: &str) -> Value {
    let shown = root.display();
    match plugin::manifest_version(root) {
        None => check(
            "plugin",
            false,
            format!("{shown} has no manifest version; {}", agent.reinstall()),
        ),
        Some(v) if v != binary_version => check(
            "plugin",
            false,
            format!(
                "stale plugin: {} ({shown} is version {v}, this clax is {binary_version})",
                agent.reinstall()
            ),
        ),
        Some(v) => match std::fs::read_to_string(root.join("scripts/ensure-clax.sh")) {
            Ok(installed) if installed != launcher() => check(
                "plugin",
                false,
                format!(
                    "stale plugin: {} ({shown} is version {v}, but its scripts/ensure-clax.sh differs from this clax's)",
                    agent.reinstall()
                ),
            ),
            _ => check("plugin", true, format!("{shown} (version {v})")),
        },
    }
}

/// `skill`: the installed `clax` skill states this binary's tool count,
/// and every file of the plugin's skills in `built` (the plugin tree this
/// binary carries, laid out as `plugins/<plugin>/skills/...`) is installed
/// as this binary has it.
pub fn skill_check(
    agent: DoctorAgent,
    root: Option<&Path>,
    tool_count: usize,
    built: &dyn FileTree,
) -> Value {
    let Some(root) = root else {
        return check("skill", false, "no installed plugin, so no installed skill");
    };
    let path = root.join("skills/clax/SKILL.md");
    let shown = path.display();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return check(
            "skill",
            false,
            format!("{shown} is missing; {}", agent.reinstall()),
        );
    };
    let (v, n) = match plugin::skill_block(&text) {
        None => {
            return check(
                "skill",
                false,
                format!(
                    "stale skill: {shown} states no plugin version or tool count, so it predates this clax ({tool_count} tools); {}",
                    agent.reinstall()
                ),
            );
        }
        Some((_, n)) if n != tool_count => {
            return check(
                "skill",
                false,
                format!(
                    "stale skill: {shown} lists {n} tools, this clax has {tool_count}; {}",
                    agent.reinstall()
                ),
            );
        }
        Some(block) => block,
    };
    let plugin = format!("plugins/{}/", agent.plugin_dir());
    let files: Vec<String> = built
        .paths()
        .into_iter()
        .filter(|p| p.starts_with(&format!("{plugin}skills/")))
        .collect();
    for file in &files {
        let installed = root.join(&file[plugin.len()..]);
        let problem = match std::fs::read(&installed) {
            Err(_) => "is missing",
            Ok(data) if built.get(file).is_none_or(|f| *f.data != *data) => {
                "differs from the one this clax was built with"
            }
            Ok(_) => continue,
        };
        return check(
            "skill",
            false,
            format!(
                "stale skill: {} {problem}; {}",
                installed.display(),
                agent.reinstall()
            ),
        );
    }
    let others = files
        .iter()
        .filter(|f| **f != format!("{plugin}skills/clax/SKILL.md"))
        .count();
    let others = match others {
        0 => String::new(),
        k => format!(", and so are its {k} other skill file(s)"),
    };
    check(
        "skill",
        true,
        format!("{shown}: plugin {v}, {n} tools, as this clax{others}"),
    )
}

/// The daemon's live sessions of `agent`, or why they could not be listed.
pub fn live_sessions(client: Option<&Client>, agent: DoctorAgent) -> Result<Vec<Value>, String> {
    let c = client.ok_or("no daemon is running")?;
    let v = c
        .get("/api/sessions?live=true")
        .map_err(|e| format!("the daemon did not list sessions: {e:#}"))?;
    Ok(v["sessions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|s| s["harness"] == agent.harness())
                .cloned()
                .collect()
        })
        .unwrap_or_default())
}

/// `mcp`: the daemon has a live session of the harness, which its MCP server
/// (or, under Pi, its extension) registers.
pub fn mcp_check(agent: DoctorAgent, sessions: &Result<Vec<Value>, String>) -> Value {
    let mut c = mcp_sessions_check(agent, sessions);
    if agent == DoctorAgent::Grok {
        let detail = format!(
            "{}\n{GROK_APPROVAL}",
            c["detail"].as_str().unwrap_or_default()
        );
        c["detail"] = Value::String(detail);
    }
    c
}

/// How Grok's per-call tool approval can be lifted for the clax tools; doctor
/// prints it and never writes it.
const GROK_APPROVAL: &str = "Grok asks before each tool call; [permission] allow = [\"MCPTool(clax_grok__*)\"] in ~/.grok/config.toml approves them all, delete included";

fn mcp_sessions_check(agent: DoctorAgent, sessions: &Result<Vec<Value>, String>) -> Value {
    let registrar = match agent {
        DoctorAgent::Pi => "the Pi extension",
        _ => "the plugin's MCP server",
    };
    match sessions {
        Err(e) => check(
            "mcp",
            false,
            format!("{e}; {registrar} starts one on its first tool call"),
        ),
        Ok(s) if s.is_empty() => {
            let hint = match agent {
                DoctorAgent::Codex => " (`codex mcp list` shows whether Codex has the server)",
                DoctorAgent::Claude => " (`/mcp` in Claude Code shows the server's state)",
                DoctorAgent::Grok => {
                    " (`grok mcp list` shows whether Grok has the clax_grok server)"
                }
                DoctorAgent::Antigravity => {
                    " (it registers a conversation's session at the conversation's first Clax tool call, not when agy starts)"
                }
                DoctorAgent::Opencode => {
                    " (it registers a session's Clax session at the session's first Clax tool call, not when opencode starts)"
                }
                DoctorAgent::Pi => "",
            };
            check(
                "mcp",
                false,
                format!(
                    "no live {} session in the daemon: start one; if one is running, {registrar} has not reached the daemon{hint}",
                    agent.display()
                ),
            )
        }
        Ok(s) => check(
            "mcp",
            true,
            format!(
                "{} live {} session(s): {}",
                s.len(),
                agent.display(),
                s.iter()
                    .map(|s| s["id"].as_str().unwrap_or("?"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
    }
}

/// `hooks`: the harness's last lines in hooks.log. Failed when the latest
/// is the launcher finding no binary, or when no Claude Code, Grok Build or
/// Antigravity hook has run. Stand-down lines are not hook runs.
pub fn hooks_check(agent: DoctorAgent, home: &Home) -> Value {
    if agent == DoctorAgent::Pi {
        return check(
            "hooks",
            true,
            "Pi runs no hooks; its extension calls the daemon itself",
        );
    }
    let lines = crate::hooklog::tail_for(home, agent.harness(), HOOK_LINES);
    let log = home.hooks_log_path();
    match lines.last() {
        None => check(
            "hooks",
            matches!(agent, DoctorAgent::Codex | DoctorAgent::Opencode),
            match agent {
                DoctorAgent::Codex => format!(
                    "no hook has run ({} has no codex line); Codex runs plugin hooks only with `features.hooks = true` and trusted hooks, which are optional",
                    log.display()
                ),
                DoctorAgent::Grok => format!(
                    "no hook has run ({} has no grok line); clax-grok's hooks run once the plugin is installed and trusted (clax init installs it with --trust)",
                    log.display()
                ),
                DoctorAgent::Antigravity => format!(
                    "no hook has run ({} has no antigravity line); clax-antigravity's hooks run on each turn of a conversation once the plugin is installed",
                    log.display()
                ),
                DoctorAgent::Opencode => format!(
                    "no hook has run ({} has no opencode line); the plugin runs them when a session that used Clax goes idle or is deleted",
                    log.display()
                ),
                _ => format!("no hook has run ({} has no claude line)", log.display()),
            },
        ),
        Some(last) => check(
            "hooks",
            !last.contains(" launcher "),
            format!(
                "last {} line(s) of {}:\n{}",
                lines.len(),
                log.display(),
                lines.join("\n")
            ),
        ),
    }
}

/// The oldest Grok Build release Clax is checked against
/// (open-questions Q3).
const MIN_GROK: semver::Version = semver::Version::new(1, 0, 45);

/// `grok`: the first `X.Y.Z` in `grok --version`'s first line; failed when
/// there is none, or it is older than [`MIN_GROK`].
pub fn grok_version_check(version_line: Option<&str>) -> Value {
    let Some(line) = version_line else {
        return check(
            "grok",
            false,
            "grok is not on PATH, or `grok --version` failed",
        );
    };
    let found = line
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|w| semver::Version::parse(w).ok());
    match found {
        Some(v) if v >= MIN_GROK => check("grok", true, line.to_string()),
        Some(v) => check(
            "grok",
            false,
            format!(
                "{line}: Clax is checked against Grok Build {MIN_GROK} and later; update Grok (v{v} is older)"
            ),
        ),
        None => check("grok", false, format!("{line}: no version found")),
    }
}

/// [`MIN_AGY`] as a version.
fn min_agy() -> semver::Version {
    semver::Version::new(MIN_AGY.0, MIN_AGY.1, MIN_AGY.2)
}

/// `antigravity`: `agy --version`'s first line names an `X.Y.Z` of at least
/// [`MIN_AGY`]; failed when `agy` did not answer, its line names no
/// version, or the version is older.
pub fn antigravity_version_check(version_line: Option<&str>) -> Value {
    let min = min_agy();
    let Some(line) = version_line else {
        return check(
            "antigravity",
            false,
            "agy is not on PATH, or `agy --version` failed: install the Antigravity CLI",
        );
    };
    let found = line
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|w| semver::Version::parse(w).ok());
    match found {
        Some(v) if v >= min => check("antigravity", true, format!("agy {v}")),
        Some(v) => check(
            "antigravity",
            false,
            format!(
                "agy {v} is older than {min}, the oldest Antigravity CLI Clax is checked against: update agy"
            ),
        ),
        None => check(
            "antigravity",
            false,
            format!("`agy --version` printed {line:?}, which names no version"),
        ),
    }
}

/// `antigravity_permissions`: whether the settings file under `root`
/// ([`settings_path`]) lets every Clax tool run without asking. A warning
/// when it does not (the rule is the person's choice); failed when the file
/// cannot be read or parsed.
pub fn antigravity_permissions_check(root: &Path) -> Value {
    const NAME: &str = "antigravity_permissions";
    let path = settings_path(root);
    let shown = path.display();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.to_string()),
    };
    match text.and_then(|t| antigravity_permissions::assess(&t)) {
        Ok(antigravity_permissions::State::Allowed) => {
            check(NAME, true, format!("{shown} allows the Clax tools"))
        }
        Ok(antigravity_permissions::State::Missing) => warn(
            NAME,
            format!(
                "{shown} does not allow the Clax tools, so Antigravity asks before each call; `{SETUP_COMMAND}` offers to add \"{PERMISSION_RULE}\""
            ),
        ),
        Ok(antigravity_permissions::State::Blocked(rules)) => warn(
            NAME,
            format!(
                "{shown} has ask or deny rules that override an allow rule for the Clax tools: {}. Remove them, then run `{SETUP_COMMAND}`",
                rules.join(", ")
            ),
        ),
        Err(e) => check(
            NAME,
            false,
            format!(
                "{shown} could not be read as Antigravity settings ({e}), so whether it approves the Clax tools is unknown: fix the file, then run `{SETUP_COMMAND}`"
            ),
        ),
    }
}

/// `antigravity_sessions`: a warning naming each live session that has a
/// `pid` (a shim registered it) and no harness session ID, which means
/// Antigravity sent that shim's tool calls without the conversation's ID;
/// the tools still work, with one session for the whole `agy` process.
/// Ok when the sessions could not be listed: `mcp` reports that.
pub fn antigravity_sessions_check(sessions: &Result<Vec<Value>, String>) -> Value {
    let s = match sessions {
        Err(e) => {
            return check(
                "antigravity_sessions",
                true,
                format!("{e}, so no session was checked"),
            );
        }
        Ok(s) => s,
    };
    let lines: Vec<String> = s
        .iter()
        .filter(|s| {
            !s["pid"].is_null() && s["harness_session_id"].as_str().is_none_or(str::is_empty)
        })
        .map(|s| {
            format!(
                "session {} (pid {}) has no conversation ID: Antigravity sent its tool calls without one, so every conversation of that agy process shares this session; check that `agy --version` is {} or later",
                s["id"].as_str().unwrap_or("?"),
                s["pid"],
                min_agy()
            )
        })
        .collect();
    if lines.is_empty() {
        check(
            "antigravity_sessions",
            true,
            "every live Antigravity session has its conversation ID",
        )
    } else {
        warn("antigravity_sessions", lines.join("\n"))
    }
}

/// `claude_copy`, for Grok Build or Antigravity: never failed. Whether the
/// Claude Code plugin has stood down under `host`, from its `standdown`
/// lines in hooks.log that name that host. Under Antigravity the copy is
/// called installed only while `<antigravity root>/.gemini/config/plugins/clax`
/// is a directory (`dirs`; `None` when HOME is not set).
pub fn claude_copy_check(home: &Home, host: DoctorAgent, dirs: Option<&Dirs>) -> Value {
    let host_word = format!("host={}", host.harness());
    let n = [
        home.hooks_log_path().with_extension("log.1"),
        home.hooks_log_path(),
    ]
    .iter()
    .filter_map(|p| std::fs::read_to_string(p).ok())
    .map(|t| {
        t.lines()
            .filter(|l| {
                l.split_whitespace().nth(1) == Some("standdown")
                    && l.split_whitespace().any(|w| w == host_word)
            })
            .count()
    })
    .sum::<usize>();
    let copy = dirs.map(|d| antigravity_plugins(d).join("clax"));
    let detail = match (host, n) {
        (DoctorAgent::Antigravity, 0) => {
            "the Claude Code plugin has not run in an Antigravity session".to_string()
        }
        (DoctorAgent::Antigravity, n) => match copy {
            Some(dir) if dir.is_dir() => format!(
                "the Claude Code plugin is installed in Antigravity and stood down {n} time(s): clax-antigravity acts instead. `agy plugin uninstall clax` removes the copy"
            ),
            Some(dir) => format!(
                "the Claude Code plugin stood down {n} time(s) in Antigravity and is no longer installed there ({} is gone)",
                dir.display()
            ),
            None => format!(
                "the Claude Code plugin stood down {n} time(s) in Antigravity; HOME is not set, so whether it is still installed is not known"
            ),
        },
        (_, 0) => "the Claude Code plugin has not run in a Grok session".to_string(),
        (_, n) => format!(
            "the Claude Code plugin is enabled in Grok and stood down {n} time(s): clax-grok acts instead. `grok plugin disable clax` removes its idle clax server"
        ),
    };
    check("claude_copy", true, detail)
}

/// The first `name` on the `PATH` value `path`.
fn on_path(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// One live session's feedback state: its watches (from
/// `/api/sessions/<id>/watches`) and push (from `/api/sessions/<id>`).
pub struct SessionFeedback {
    pub id: String,
    pub watches: Option<Value>,
    pub push: Option<Value>,
}

/// `feedback`: for each live session, how many artifacts it watches (and with
/// replies armed) and whether comments can be pushed to it.
pub fn feedback_check(sessions: &Result<Vec<SessionFeedback>, String>) -> Value {
    let s = match sessions {
        Err(e) => return check("feedback", false, e.clone()),
        Ok(s) if s.is_empty() => {
            return check("feedback", true, "no live session to deliver comments to");
        }
        Ok(s) => s,
    };
    let mut ok = true;
    let lines: Vec<String> = s
        .iter()
        .map(|f| {
            let watches = match f.watches.as_ref().and_then(|w| w["watches"].as_array()) {
                Some(w) => format!(
                    "{} watch(es), {} with replies armed",
                    w.len(),
                    w.iter().filter(|w| w["replies_armed"] == true).count()
                ),
                None => {
                    ok = false;
                    "watches unavailable".into()
                }
            };
            let push = match f.push.as_ref() {
                Some(p) if p["available"] == true => {
                    format!("push {}", p["tier"].as_str().unwrap_or("on"))
                }
                Some(p) => format!("push off: {}", p["reason"].as_str().unwrap_or("unknown")),
                None => {
                    ok = false;
                    "push unavailable".into()
                }
            };
            format!("session {}: {watches}; {push}", f.id)
        })
        .collect();
    check("feedback", ok, lines.join("\n"))
}

/// `channel` (Claude Code): whether the installed plugin declares the Clax
/// channel, and how the latest Claude Code session was launched (the
/// shim's `channel` line in hooks.log). The channel is opt-in, so only a
/// manifest without it fails.
pub fn channel_check(root: Option<&Path>, home: &Home) -> Value {
    let declared = root
        .and_then(|r| read_json(&r.join(".claude-plugin/plugin.json")))
        .is_some_and(|m| m["channels"] == json!([{"server": "clax"}]));
    if !declared {
        return check(
            "channel",
            false,
            "the installed plugin does not declare the clax channel; run `clax init` to install the current plugin",
        );
    }
    let launch = clax_mcp::channel::LAUNCH;
    let last = crate::hooklog::tail_for(home, "claude", 200)
        .into_iter()
        .rev()
        .find(|l| {
            l.split_once(' ')
                .is_some_and(|(_, rest)| rest.starts_with("channel "))
        });
    let detail = match last {
        None => format!(
            "no Claude Code session has started the shim yet. To wake idle sessions through the channel, launch `{launch}`; without it the skill runs `clax feedback follow --once` in the background"
        ),
        Some(l) if l.contains("launch_flag=present") => format!(
            "the latest session ({}) was launched with the channel: {l}. Claude Code does not tell Clax whether the channel registered; its startup screen says so. If it says the channel was blocked, relaunch without the flag to use the background fallback",
            l.split(' ').next().unwrap_or_default()
        ),
        Some(l) => format!(
            "the latest session ({}) was launched without the channel ({l}); idle sessions wake through the skill's background `clax feedback follow --once`. For the channel, launch `{launch}` (research preview, CLI only, claude.ai or Console login; on Team and Enterprise an Owner must turn channels on)",
            l.split(' ').next().unwrap_or_default()
        ),
    };
    check("channel", true, detail)
}

/// Every layered check for `agent`.
pub fn checks(agent: DoctorAgent, home: &Home, client: Option<&Client>) -> Vec<Value> {
    let version = env!("CARGO_PKG_VERSION");
    let exe = std::env::current_exe().unwrap_or_default();
    let dirs = Dirs::from_env(|k| std::env::var(k).ok());
    let pi = match &dirs {
        Some(dirs) if agent == DoctorAgent::Pi => Some(pi_found(dirs, &PiProbe::run())),
        _ => None,
    };
    let (plugin, plugin_root) = match (&dirs, &pi) {
        (_, Some(found)) => pi_plugin_check(found, version),
        (Some(dirs), None) => plugin_check(agent, dirs, version),
        (None, None) => (check("plugin", false, "HOME is not set"), None),
    };
    // The pin of the installed plugin's wrapper, else of the one built in.
    let wrapper = plugin_root
        .as_ref()
        .and_then(|r| std::fs::read_to_string(r.join("scripts/ensure-clax.sh")).ok())
        .unwrap_or_else(|| launcher().to_string());
    let pin = crate::plugin_bin::pinned_version(&wrapper);
    let clax_bin = std::env::var("CLAX_BIN").ok();
    let r = crate::plugin_bin::resolve(home, clax_bin.as_deref(), pin.as_deref());
    let mut out = vec![binary_check(&exe, version, &r, pin.as_deref())];
    out.push(upgrade_check(home, client.map(|c| c.info.version.as_str())));
    out.push(plugin);
    if let Some(found) = &pi {
        out.push(pi_double_load_check(found));
    }
    out.push(match &dirs {
        Some(_) => skill_check(
            agent,
            plugin_root.as_deref(),
            ClaxTools::tool_count(),
            crate::embedded().plugins(),
        ),
        None => check("skill", false, "HOME is not set"),
    });
    let sessions = live_sessions(client, agent);
    out.push(mcp_check(agent, &sessions));
    out.push(hooks_check(agent, home));
    if agent == DoctorAgent::Grok {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let line = on_path(&path, "grok").and_then(|g| version_line(&g));
        out.push(grok_version_check(line.as_deref()));
        out.push(claude_copy_check(home, agent, dirs.as_ref()));
    }
    let feedback = sessions.as_ref().map_err(String::clone).map(|list| {
        list.iter()
            .map(|s| {
                let id = s["id"].as_str().unwrap_or_default().to_string();
                let c = client.expect("sessions were listed through the client");
                SessionFeedback {
                    watches: c.get(&format!("/api/sessions/{id}/watches")).ok(),
                    push: c
                        .get(&format!("/api/sessions/{id}"))
                        .ok()
                        .map(|v| v["push"].clone()),
                    id,
                }
            })
            .collect()
    });
    out.push(feedback_check(&feedback));
    if agent == DoctorAgent::Antigravity {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let line = on_path(&path, "agy").and_then(|a| version_line(&a));
        out.push(antigravity_version_check(line.as_deref()));
        out.push(match &dirs {
            Some(dirs) => antigravity_permissions_check(&dirs.antigravity_root),
            None => check("antigravity_permissions", false, "HOME is not set"),
        });
        out.push(antigravity_sessions_check(&sessions));
        out.push(claude_copy_check(home, agent, dirs.as_ref()));
    }
    if agent == DoctorAgent::Claude {
        out.push(channel_check(plugin_root.as_deref(), home));
    }
    out
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::embedded::MemTree;

    /// The plugins' skill files as the checkout has them, at their paths in
    /// the plugin tree the binary carries.
    fn built() -> MemTree {
        MemTree(
            [
                (
                    "plugins/claude-code/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/claude-code/skills/clax/SKILL.md"),
                ),
                (
                    "plugins/clax/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/clax/skills/clax/SKILL.md"),
                ),
                (
                    "plugins/clax-grok/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/clax-grok/skills/clax/SKILL.md"),
                ),
                (
                    "plugins/clax-antigravity/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/clax-antigravity/skills/clax/SKILL.md"),
                ),
                (
                    "plugins/clax-antigravity/skills/clax/references/asking.md",
                    include_str!(
                        "../../../../plugins/clax-antigravity/skills/clax/references/asking.md"
                    ),
                ),
                (
                    "plugins/clax-antigravity/skills/clax/references/runtime-capabilities.md",
                    include_str!(
                        "../../../../plugins/clax-antigravity/skills/clax/references/runtime-capabilities.md"
                    ),
                ),
                (
                    "plugins/clax-antigravity/skills/clax/references/tools.md",
                    include_str!(
                        "../../../../plugins/clax-antigravity/skills/clax/references/tools.md"
                    ),
                ),
                (
                    "plugins/clax-antigravity/skills/clax/references/working-beside-others.md",
                    include_str!(
                        "../../../../plugins/clax-antigravity/skills/clax/references/working-beside-others.md"
                    ),
                ),
                (
                    "plugins/opencode/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/opencode/skills/clax/SKILL.md"),
                ),
                (
                    "plugins/pi/skills/clax/SKILL.md",
                    include_str!("../../../../plugins/pi/skills/clax/SKILL.md"),
                ),
            ]
            .into_iter()
            .map(|(p, t)| (p.to_string(), t.as_bytes().to_vec()))
            .collect(),
        )
    }

    /// A temp HOME with each harness's directory under it.
    struct Fixture {
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Fixture {
            Fixture {
                dir: tempfile::tempdir().unwrap(),
            }
        }
        fn home(&self) -> &Path {
            self.dir.path()
        }
        fn dirs(&self) -> Dirs {
            let home = self.home().display().to_string();
            Dirs::from_env(|k| (k == "HOME").then(|| home.clone())).unwrap()
        }
        fn write(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.home().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        }
        /// A plugin copy at `rel` with `manifest` at `version`, the launcher and
        /// the skills as [`built`] has them.
        fn plugin(&self, rel: &str, manifest: &str, version: &str, agent: DoctorAgent) -> PathBuf {
            self.write(
                &format!("{rel}/{manifest}"),
                &json!({"name": "clax", "version": version}).to_string(),
            );
            self.write(&format!("{rel}/scripts/ensure-clax.sh"), launcher());
            self.skills(rel, agent);
            self.home().join(rel)
        }
        /// `agent`'s skill files from [`built`], under the plugin copy at `rel`.
        fn skills(&self, rel: &str, agent: DoctorAgent) {
            let plugin = format!("plugins/{}/", agent.plugin_dir());
            for (path, data) in built().0 {
                if let Some(sub) = path.strip_prefix(&plugin) {
                    self.write(&format!("{rel}/{sub}"), std::str::from_utf8(&data).unwrap());
                }
            }
        }
        /// A Pi package root at `rel` naming the Clax package at this
        /// binary's version, with the launcher and the skills as [`built`]
        /// has them.
        fn pi_package(&self, rel: &str) -> PathBuf {
            self.write(
                &format!("{rel}/package.json"),
                &json!({"name": PI_PACKAGE, "version": V}).to_string(),
            );
            self.write(&format!("{rel}/scripts/ensure-clax.sh"), launcher());
            self.skills(rel, DoctorAgent::Pi);
            self.home().join(rel)
        }
        fn pi_probe(&self, project: Option<PathBuf>, list: Result<String, String>) -> PiProbe {
            PiProbe { project, list }
        }
        /// The Clax home under this HOME.
        fn clax_home(&self) -> Home {
            Home::at(self.home().join("ax"))
        }
        /// Adds `channels: [{"server": "clax"}]` to the Claude Code manifest
        /// of the plugin copy at `root`.
        fn write_manifest_channels(&self, root: &Path) {
            let path = root.join(".claude-plugin/plugin.json");
            let mut m: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            m["channels"] = json!([{"server": "clax"}]);
            std::fs::write(&path, m.to_string()).unwrap();
        }
    }

    const V: &str = env!("CARGO_PKG_VERSION");

    #[test]
    fn dirs_default_under_home_and_honour_overrides() {
        let d = Dirs::from_env(|k| match k {
            "HOME" => Some("/h".into()),
            "CODEX_HOME" => Some("/cx".into()),
            "CLAUDE_CONFIG_DIR" => Some(String::new()),
            _ => None,
        })
        .unwrap();
        assert_eq!(d.codex_home, PathBuf::from("/cx"));
        assert_eq!(d.claude_dir, PathBuf::from("/h/.claude"));
        assert_eq!(d.pi_dir, PathBuf::from("/h/.pi/agent"));
        assert_eq!(d.grok_home, PathBuf::from("/h/.grok"));
        assert_eq!(d.antigravity_root, PathBuf::from("/h"));
        assert_eq!(d.opencode_config, PathBuf::from("/h/.config/opencode"));
        assert!(Dirs::from_env(|_| None).is_none());
    }

    #[test]
    fn the_opencode_config_is_its_own_variable_else_under_xdg_config_home() {
        let with = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, String)> = vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            Dirs::from_env(move |k| {
                (k == "HOME")
                    .then(|| "/h".to_string())
                    .or_else(|| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
            })
            .unwrap()
            .opencode_config
        };
        assert_eq!(
            with(&[("XDG_CONFIG_HOME", "/x")]),
            PathBuf::from("/x/opencode")
        );
        assert_eq!(
            with(&[("XDG_CONFIG_HOME", "/x"), ("OPENCODE_CONFIG_DIR", "/o")]),
            PathBuf::from("/o")
        );
        assert_eq!(
            with(&[("XDG_CONFIG_HOME", ""), ("OPENCODE_CONFIG_DIR", "")]),
            PathBuf::from("/h/.config/opencode")
        );
    }

    #[test]
    fn dirs_expand_a_tilde_and_resolve_relative_values_against_home() {
        let d = Dirs::from_env(|k| match k {
            "HOME" => Some("/h".into()),
            "CODEX_HOME" => Some("~".into()),
            "CLAUDE_CONFIG_DIR" => Some("cfg/claude".into()),
            "PI_CODING_AGENT_DIR" => Some("~/.pi/agent".into()),
            "GROK_HOME" => Some("g".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(d.codex_home, PathBuf::from("/h"));
        assert_eq!(d.claude_dir, PathBuf::from("/h/cfg/claude"));
        assert_eq!(d.pi_dir, PathBuf::from("/h/.pi/agent"));
        assert_eq!(d.grok_home, PathBuf::from("/h/g"));
    }

    #[test]
    fn a_current_codex_cache_copy_passes_plugin_and_skill() {
        let f = Fixture::new();
        let root = f.plugin(
            &format!(".codex/plugins/cache/clax/clax/{V}"),
            ".codex-plugin/plugin.json",
            V,
            DoctorAgent::Codex,
        );
        let (p, found) = plugin_check(DoctorAgent::Codex, &f.dirs(), V);
        assert_eq!(p["ok"], true, "{p}");
        assert_eq!(found.as_deref(), Some(root.as_path()));
        let s = skill_check(
            DoctorAgent::Codex,
            found.as_deref(),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], true, "{s}");
    }

    #[test]
    fn the_opencode_copy_clax_init_installs_passes_plugin_and_skill() {
        let f = Fixture::new();
        let (p, found) = plugin_check(DoctorAgent::Opencode, &f.dirs(), V);
        assert_eq!(p["ok"], false, "{p}");
        let root = f.plugin(
            ".config/opencode/plugins/clax",
            "package.json",
            V,
            DoctorAgent::Opencode,
        );
        assert_eq!(found, None);
        let (p, found) = plugin_check(DoctorAgent::Opencode, &f.dirs(), V);
        assert_eq!(p["ok"], true, "{p}");
        assert_eq!(found.as_deref(), Some(root.as_path()));
        let s = skill_check(
            DoctorAgent::Opencode,
            found.as_deref(),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], true, "{s}");
    }

    #[test]
    fn a_cache_copy_under_the_previous_name_is_not_this_plugin() {
        const OLD: &str = concat!("arti", "fax");
        let f = Fixture::new();
        f.plugin(
            &format!(".codex/plugins/cache/{OLD}/{OLD}/0.2.0"),
            ".codex-plugin/plugin.json",
            V,
            DoctorAgent::Codex,
        );
        let (p, found) = plugin_check(DoctorAgent::Codex, &f.dirs(), V);
        assert_eq!(p["ok"], false, "{p}");
        assert_eq!(found, None);
    }

    #[test]
    fn a_claude_install_under_the_previous_name_is_not_this_plugin() {
        const OLD: &str = concat!("arti", "fax");
        let f = Fixture::new();
        let listed = f.plugin(
            &format!("elsewhere/{OLD}"),
            ".claude-plugin/plugin.json",
            V,
            DoctorAgent::Claude,
        );
        f.write(
            ".claude/plugins/installed_plugins.json",
            &json!({"version": 2, "plugins": {
                format!("{OLD}@{OLD}"): [{"scope": "user", "installPath": listed}]
            }})
            .to_string(),
        );
        f.plugin(
            &format!(".claude/plugins/cache/{OLD}/{OLD}/0.2.0"),
            ".claude-plugin/plugin.json",
            V,
            DoctorAgent::Claude,
        );
        assert_eq!(
            plugin_roots(DoctorAgent::Claude, &f.dirs()),
            Vec::<PathBuf>::new()
        );
        let (p, found) = plugin_check(DoctorAgent::Claude, &f.dirs(), V);
        assert_eq!(p["ok"], false, "{p}");
        assert_eq!(found, None);
    }

    #[test]
    fn a_codex_copy_of_another_version_is_a_stale_plugin() {
        let f = Fixture::new();
        f.plugin(
            ".codex/plugins/cache/clax/clax/0.1.0",
            ".codex-plugin/plugin.json",
            "0.1.0",
            DoctorAgent::Codex,
        );
        let (p, _) = plugin_check(DoctorAgent::Codex, &f.dirs(), V);
        assert_eq!(p["ok"], false);
        let detail = p["detail"].as_str().unwrap();
        assert!(
            detail.starts_with("stale plugin: reinstall with `codex plugin add clax@clax`")
                && detail.contains("version 0.1.0"),
            "{detail}"
        );
    }

    #[test]
    fn a_copy_with_an_old_launcher_is_a_stale_plugin() {
        let f = Fixture::new();
        f.plugin(
            &format!(".codex/plugins/cache/clax/clax/{V}"),
            ".codex-plugin/plugin.json",
            V,
            DoctorAgent::Codex,
        );
        f.write(
            &format!(".codex/plugins/cache/clax/clax/{V}/scripts/ensure-clax.sh"),
            "#!/bin/sh\n",
        );
        let (p, _) = plugin_check(DoctorAgent::Codex, &f.dirs(), V);
        assert_eq!(p["ok"], false);
        assert!(
            p["detail"]
                .as_str()
                .unwrap()
                .contains("ensure-clax.sh differs"),
            "{p}"
        );
    }

    #[test]
    fn the_newest_codex_copy_is_checked() {
        let f = Fixture::new();
        f.plugin(
            ".codex/plugins/cache/clax/clax/0.1.0",
            ".codex-plugin/plugin.json",
            "0.1.0",
            DoctorAgent::Codex,
        );
        let new = f.plugin(
            &format!(".codex/plugins/cache/clax/clax/{V}"),
            ".codex-plugin/plugin.json",
            V,
            DoctorAgent::Codex,
        );
        assert_eq!(plugin_roots(DoctorAgent::Codex, &f.dirs())[0], new);
    }

    #[test]
    fn no_plugin_says_where_it_looked_and_how_to_install() {
        let f = Fixture::new();
        for agent in [
            DoctorAgent::Claude,
            DoctorAgent::Codex,
            DoctorAgent::Grok,
            DoctorAgent::Antigravity,
            DoctorAgent::Pi,
        ] {
            let (p, root) = plugin_check(agent, &f.dirs(), V);
            assert_eq!(p["ok"], false);
            assert!(root.is_none());
            assert!(
                p["detail"].as_str().unwrap().contains("install it with"),
                "{p}"
            );
            let s = skill_check(agent, None, 22, &built());
            assert_eq!(s["ok"], false);
        }
    }

    #[test]
    fn claude_plugins_come_from_installed_plugins_json_and_the_cache() {
        let f = Fixture::new();
        let listed = f.plugin(
            "elsewhere/clax",
            ".claude-plugin/plugin.json",
            V,
            DoctorAgent::Claude,
        );
        f.write(
            ".claude/plugins/installed_plugins.json",
            &json!({"version": 2, "plugins": {
                "clax@clax": [{"scope": "user", "installPath": listed}],
                "other@x": [{"installPath": "/nope"}]
            }})
            .to_string(),
        );
        let cached = f.plugin(
            ".claude/plugins/cache/clax/clax/0.1.0",
            ".claude-plugin/plugin.json",
            "0.1.0",
            DoctorAgent::Claude,
        );
        assert_eq!(
            plugin_roots(DoctorAgent::Claude, &f.dirs()),
            vec![listed, cached]
        );
        let (p, _) = plugin_check(DoctorAgent::Claude, &f.dirs(), V);
        assert_eq!(p["ok"], true, "{p}");
    }

    #[test]
    fn pi_packages_are_settings_entries_naming_the_clax_package() {
        let f = Fixture::new();
        let pi = f.pi_package("checkout/plugins/pi");
        f.write("other/package.json", &json!({"name": "other"}).to_string());
        // An npm package that is installed but is not Clax's.
        f.write(
            ".pi/agent/npm/node_modules/x/package.json",
            &json!({"name": "x"}).to_string(),
        );
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": ["npm:x", f.home().join("other"), {"source": pi}]}).to_string(),
        );
        assert_eq!(plugin_roots(DoctorAgent::Pi, &f.dirs()), vec![pi.clone()]);
        let s = skill_check(
            DoctorAgent::Pi,
            Some(&pi),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], true, "{s}");
    }

    #[test]
    fn a_pi_npm_install_in_user_scope_is_found_under_the_agent_dir() {
        let f = Fixture::new();
        let root = f.pi_package(".pi/agent/npm/node_modules/@empathic/clax-pi");
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": [format!("npm:{PI_PACKAGE}@{V}")]}).to_string(),
        );
        assert_eq!(plugin_roots(DoctorAgent::Pi, &f.dirs()), vec![root.clone()]);
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(None, Err("pi is not on PATH".into())),
        );
        let (p, got) = pi_plugin_check(&found, V);
        assert_eq!(p["ok"], true, "{p}");
        assert_eq!(got.as_deref(), Some(root.as_path()));
        let d = p["detail"].as_str().unwrap();
        assert!(
            d.contains("`pi list` did not run (pi is not on PATH)")
                && d.contains("from the settings files alone"),
            "{d}"
        );
    }

    #[test]
    fn pi_git_installs_are_found_by_host_and_path_without_the_ref() {
        let f = Fixture::new();
        let a = f.pi_package(".pi/agent/git/github.com/someone/clax-pi");
        let b = f.pi_package(".pi/agent/git/git.example.com/team/pi/clax");
        let c = f.pi_package(".pi/agent/git/example.org/x/y");
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": [
                "git:github.com/someone/clax-pi@v1",
                "https://git.example.com/team/pi/clax.git",
                {"source": "git:git@example.org:x/y"},
                "git:github.com/someone/missing"
            ]})
            .to_string(),
        );
        let mut got = plugin_roots(DoctorAgent::Pi, &f.dirs());
        got.sort();
        let mut want = vec![a, b, c];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn pi_git_sources_parse_in_each_form_pi_accepts() {
        let git = |host: &str, path: &str| PiSource::Git {
            host: host.into(),
            path: path.into(),
        };
        for (source, want) in [
            (
                "git:github.com/empathic/clax@v0.4.1",
                git("github.com", "empathic/clax"),
            ),
            (
                "https://git.example.com/tools/clax-pi.git",
                git("git.example.com", "tools/clax-pi"),
            ),
            (
                "git:git@github.com:empathic/clax-fork@main",
                git("github.com", "empathic/clax-fork"),
            ),
            (
                "git:github:empathic/clax#v0.4.1",
                git("github.com", "empathic/clax"),
            ),
            ("git:gitlab:team/clax", git("gitlab.com", "team/clax")),
            (
                "ssh://git@Example.org:2222/x/y.git#main",
                git("example.org", "x/y"),
            ),
            ("git:empathic/clax", git("github.com", "empathic/clax")),
            (
                "git:github.com/../x",
                PiSource::Local("git:github.com/../x".into()),
            ),
            ("github.com/x/y", PiSource::Local("github.com/x/y".into())),
            (
                "npm:@empathic/clax-pi@0.4.1",
                PiSource::Npm {
                    name: "@empathic/clax-pi".into(),
                },
            ),
            (
                "npm:tool@1",
                PiSource::Npm {
                    name: "tool".into(),
                },
            ),
        ] {
            assert_eq!(parse_pi_source(source), want, "{source}");
        }
    }

    #[test]
    fn pi_project_settings_resolve_against_the_projects_pi_dir() {
        let f = Fixture::new();
        let npm = f.pi_package("proj/.pi/npm/node_modules/@empathic/clax-pi");
        let local = f.pi_package("proj/vendor/clax-pi");
        let git = f.pi_package("proj/.pi/git/github.com/someone/clax-pi");
        f.write(
            "proj/.pi/settings.json",
            &json!({"packages": [
                format!("npm:{PI_PACKAGE}"),
                "../vendor/clax-pi",
                "git:github.com/someone/clax-pi"
            ]})
            .to_string(),
        );
        // Without a project, only the user settings count.
        assert_eq!(
            plugin_roots(DoctorAgent::Pi, &f.dirs()),
            Vec::<PathBuf>::new()
        );
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(Some(f.home().join("proj")), Err("no pi".into())),
        );
        let mut got = found.roots();
        got.sort();
        let mut want = vec![npm, local, git];
        want.sort();
        assert_eq!(got, want);
        assert!(
            found.packages.iter().all(|p| p.scope == PiScope::Project),
            "{:?}",
            found.packages
        );
        let (p, _) = pi_plugin_check(&found, V);
        assert_eq!(p["ok"], true, "{p}");

        // `pi list --no-approve` shows no project package.
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(
                Some(f.home().join("proj")),
                Ok("No packages installed.\n".into()),
            ),
        );
        let (p, _) = pi_plugin_check(&found, V);
        assert_eq!(p["ok"], true, "{p}");
        let d = p["detail"].as_str().unwrap();
        assert!(!d.contains("note:"), "{d}");
    }

    #[test]
    fn pi_list_output_parses_into_sources_scopes_and_paths() {
        let text = "\x1b[1mUser packages:\x1b[22m\n  npm:@empathic/clax-pi\n\x1b[2m    /a/npm/node_modules/@empathic/clax-pi\x1b[22m\n  https://github.com/x/y\n    /a/git/github.com/x/y\n  ./missing (filtered)\n\n\x1b[1mProject packages:\x1b[22m\n  ../vendor/clax-pi\n    /p/vendor/clax-pi\n";
        assert_eq!(
            parse_pi_list(text),
            vec![
                PiListed {
                    source: "npm:@empathic/clax-pi".into(),
                    scope: PiScope::User,
                    path: Some(PathBuf::from("/a/npm/node_modules/@empathic/clax-pi")),
                },
                PiListed {
                    source: "https://github.com/x/y".into(),
                    scope: PiScope::User,
                    path: Some(PathBuf::from("/a/git/github.com/x/y")),
                },
                PiListed {
                    source: "./missing".into(),
                    scope: PiScope::User,
                    path: None,
                },
                PiListed {
                    source: "../vendor/clax-pi".into(),
                    scope: PiScope::Project,
                    path: Some(PathBuf::from("/p/vendor/clax-pi")),
                },
            ]
        );
        assert_eq!(parse_pi_list("No packages installed.\n"), vec![]);
    }

    #[test]
    fn pi_list_and_the_settings_files_are_merged_and_disagreements_named() {
        let f = Fixture::new();
        let from_settings = f.pi_package(".pi/agent/npm/node_modules/@empathic/clax-pi");
        let from_list = f.pi_package("global/lib/node_modules/@empathic/clax-pi");
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": [format!("npm:{PI_PACKAGE}")]}).to_string(),
        );
        let list = format!(
            "User packages:\n  npm:{PI_PACKAGE}\n    {}\n",
            from_list.display()
        );
        let found = pi_found(&f.dirs(), &f.pi_probe(None, Ok(list)));
        let mut got = found.roots();
        got.sort();
        let mut want = vec![from_settings.clone(), from_list.clone()];
        want.sort();
        assert_eq!(got, want);
        let (p, _) = pi_plugin_check(&found, V);
        assert_eq!(p["ok"], true, "a disagreement alone does not fail: {p}");
        let d = p["detail"].as_str().unwrap();
        assert!(
            d.contains(&format!(
                "`pi list` shows {}, which the settings files do not lead to",
                from_list.display()
            )),
            "{d}"
        );
        assert!(
            d.contains(&format!(
                "the settings files lead to {}, which `pi list` does not show",
                from_settings.display()
            )),
            "{d}"
        );

        // When both agree, the detail names no disagreement.
        let list = format!(
            "User packages:\n  npm:{PI_PACKAGE}\n    {}\n",
            from_settings.display()
        );
        let found = pi_found(&f.dirs(), &f.pi_probe(None, Ok(list)));
        assert_eq!(found.roots(), vec![from_settings]);
        let (p, _) = pi_plugin_check(&found, V);
        let d = p["detail"].as_str().unwrap();
        assert!(!d.contains("note:"), "{d}");
    }

    #[test]
    fn two_pi_entries_loading_the_clax_package_are_named() {
        let f = Fixture::new();
        f.pi_package(".pi/agent/npm/node_modules/@empathic/clax-pi");
        let local = f.pi_package("marketplace/plugins/pi");
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": [format!("npm:{PI_PACKAGE}"), local]}).to_string(),
        );
        let found = pi_found(&f.dirs(), &f.pi_probe(None, Err("no pi".into())));
        let c = pi_double_load_check(&found);
        assert_eq!(c["name"], "double_load");
        assert_eq!(c["ok"], false, "Pi does not start: {c}");
        let d = c["detail"].as_str().unwrap();
        assert!(d.contains("does not start. Remove"), "{d}");
        assert!(
            d.contains(&format!("npm:{PI_PACKAGE} (user)"))
                && d.contains(&format!("{} (user)", local.display())),
            "{d}"
        );
        assert!(
            d.contains(&format!("`pi remove npm:{PI_PACKAGE}`"))
                && d.contains(&format!("`pi remove {}`", local.display())),
            "{d}"
        );

        // The same npm package in user and project settings is one package:
        // the project entry replaces the user entry.
        f.write(
            ".pi/agent/settings.json",
            &json!({"packages": [format!("npm:{PI_PACKAGE}")]}).to_string(),
        );
        f.pi_package("proj/.pi/npm/node_modules/@empathic/clax-pi");
        f.write(
            "proj/.pi/settings.json",
            &json!({"packages": [format!("npm:{PI_PACKAGE}")]}).to_string(),
        );
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(Some(f.home().join("proj")), Err("no pi".into())),
        );
        let c = pi_double_load_check(&found);
        assert_eq!(c["detail"], "Pi loads one copy of the Clax package", "{c}");

        // A project entry of another source is a second copy, removed with
        // `-l`, in the project.
        f.pi_package("proj/vendor/clax-pi");
        f.write(
            "proj/.pi/settings.json",
            &json!({"packages": ["../vendor/clax-pi"]}).to_string(),
        );
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(Some(f.home().join("proj")), Err("no pi".into())),
        );
        let c = pi_double_load_check(&found);
        assert_eq!(c["ok"], true, "Pi may not trust the project: {c}");
        let d = c["detail"].as_str().unwrap().to_string();
        assert!(d.contains("does not start in a project it trusts"), "{d}");
        assert!(
            d.contains(
                "../vendor/clax-pi (project, loaded when Pi trusts the project): `pi remove -l ../vendor/clax-pi`"
            )
                && d.contains(&format!(
                    "npm:{PI_PACKAGE} (user): `pi remove npm:{PI_PACKAGE}`"
                )),
            "{d}"
        );

        // One entry: nothing to name.
        f.write(
            "proj/.pi/settings.json",
            &json!({"packages": []}).to_string(),
        );
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(Some(f.home().join("proj")), Err("no pi".into())),
        );
        let c = pi_double_load_check(&found);
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c["detail"], "Pi loads one copy of the Clax package", "{c}");
    }

    #[test]
    fn pi_list_runs_without_trusting_the_project() {
        let f = Fixture::new();
        let args = f.home().join("args");
        let pi = clax_fake_exe::install(
            &f.home().join("pi"),
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho 'No packages installed.'\n",
                args.display()
            ),
        );
        assert_eq!(run_pi_list(&pi).as_deref(), Ok("No packages installed.\n"));
        assert_eq!(
            std::fs::read_to_string(&args).unwrap(),
            "list\n--no-approve\n"
        );
    }

    #[test]
    fn no_pi_package_suggests_the_npm_install_then_clax_init() {
        let f = Fixture::new();
        let found = pi_found(
            &f.dirs(),
            &f.pi_probe(Some(f.home().join("proj")), Ok(String::new())),
        );
        let (p, root) = pi_plugin_check(&found, V);
        assert_eq!(p["ok"], false);
        assert!(root.is_none());
        let d = p["detail"].as_str().unwrap();
        assert!(
            d.contains("install it with `pi install npm:@empathic/clax-pi`, or `clax init`"),
            "{d}"
        );
        assert!(d.contains("proj/.pi/settings.json"), "{d}");
        assert!(
            DoctorAgent::Pi
                .reinstall()
                .starts_with("reinstall with `pi install npm:@empathic/clax-pi`"),
        );
    }

    #[test]
    fn a_skill_without_the_block_or_with_another_count_is_stale() {
        let f = Fixture::new();
        let root = f.home().join("p");
        f.write(
            "p/skills/clax/SKILL.md",
            "# Clax\n\nThe tools are exposed as the `clax` MCP server (`publish`).\n",
        );
        let s = skill_check(DoctorAgent::Codex, Some(&root), 22, &built());
        assert_eq!(s["ok"], false);
        let d = s["detail"].as_str().unwrap();
        assert!(
            d.starts_with("stale skill:") && d.contains("codex plugin add"),
            "{d}"
        );
        f.write(
            "p/skills/clax/SKILL.md",
            "This is Clax plugin 0.2.0. It provides 14 tools as the `clax` MCP server",
        );
        let s = skill_check(DoctorAgent::Codex, Some(&root), 22, &built());
        assert!(
            s["detail"]
                .as_str()
                .unwrap()
                .contains("lists 14 tools, this clax has 22"),
            "{s}"
        );
        f.write(
            "p/skills/clax/SKILL.md",
            "This is Clax plugin 0.2.0. It provides 22 tools, edited",
        );
        let s = skill_check(DoctorAgent::Codex, Some(&root), 22, &built());
        assert!(
            s["detail"]
                .as_str()
                .unwrap()
                .contains("differs from the one this clax was built with"),
            "{s}"
        );
    }

    #[test]
    fn the_built_skills_state_this_binarys_tool_count() {
        for agent in [
            DoctorAgent::Claude,
            DoctorAgent::Codex,
            DoctorAgent::Grok,
            DoctorAgent::Antigravity,
            DoctorAgent::Pi,
        ] {
            let path = format!("plugins/{}/skills/clax/SKILL.md", agent.plugin_dir());
            assert_eq!(
                plugin::skill_block(std::str::from_utf8(&built().0[&path]).unwrap()),
                Some((V.to_string(), ClaxTools::tool_count())),
                "{agent:?}"
            );
        }
    }

    #[test]
    fn every_skill_the_plugin_carries_is_checked() {
        let f = Fixture::new();
        let root = f.plugin("p", ".codex-plugin/plugin.json", V, DoctorAgent::Codex);
        let mut tree = built();
        let skill = "---\nname: other\ndescription: Another skill\n---\n";
        tree.0
            .insert("plugins/clax/skills/other/SKILL.md".into(), skill.into());
        // Another plugin's skill is not this one's.
        tree.0.insert(
            "plugins/clax-grok/skills/grok-only/SKILL.md".into(),
            skill.into(),
        );
        let check = || {
            skill_check(
                DoctorAgent::Codex,
                Some(&root),
                ClaxTools::tool_count(),
                &tree,
            )
        };
        let other = root.join("skills/other/SKILL.md");
        let reinstall = DoctorAgent::Codex.reinstall();
        assert_eq!(
            check()["detail"],
            format!("stale skill: {} is missing; {reinstall}", other.display())
        );
        f.write("p/skills/other/SKILL.md", "edited\n");
        assert_eq!(
            check()["detail"],
            format!(
                "stale skill: {} differs from the one this clax was built with; {reinstall}",
                other.display()
            )
        );
        f.write("p/skills/other/SKILL.md", skill);
        let s = check();
        assert_eq!(s["ok"], true, "{s}");
        assert!(
            s["detail"]
                .as_str()
                .unwrap()
                .ends_with("as this clax, and so are its 1 other skill file(s)"),
            "{s}"
        );
    }

    #[test]
    fn mcp_needs_a_live_session_of_the_harness() {
        let none = mcp_check(DoctorAgent::Codex, &Ok(vec![]));
        assert_eq!(none["ok"], false);
        assert!(
            none["detail"]
                .as_str()
                .unwrap()
                .contains("no live Codex session"),
            "{none}"
        );
        let down = mcp_check(DoctorAgent::Claude, &Err("no daemon is running".into()));
        assert_eq!(down["ok"], false);
        let live = mcp_check(
            DoctorAgent::Codex,
            &Ok(vec![json!({"id": "s1", "harness": "codex"})]),
        );
        assert_eq!(live["ok"], true);
        assert!(live["detail"].as_str().unwrap().contains("s1"), "{live}");
    }

    #[test]
    fn hooks_shows_the_agents_last_lines_and_fails_on_a_missing_binary() {
        let f = Fixture::new();
        let home = Home::at(f.home().join("ax"));
        let none = hooks_check(DoctorAgent::Codex, &home);
        assert_eq!(none["ok"], true);
        assert!(
            none["detail"]
                .as_str()
                .unwrap()
                .starts_with("no hook has run"),
            "{none}"
        );
        assert_eq!(hooks_check(DoctorAgent::Claude, &home)["ok"], false);
        assert_eq!(hooks_check(DoctorAgent::Pi, &home)["ok"], true);
        crate::hooklog::append(&home, "t1 hook agent=codex event=stop exit=0 stderr=\"\"");
        crate::hooklog::append(&home, "t2 hook agent=claude event=stop exit=0 stderr=\"\"");
        let ok = hooks_check(DoctorAgent::Codex, &home);
        assert_eq!(ok["ok"], true);
        let d = ok["detail"].as_str().unwrap();
        assert!(d.contains("t1") && !d.contains("t2"), "{d}");
        crate::hooklog::append(
            &home,
            "t3 launcher mode=hook agent=codex exit=0 reason=\"no binary found\"",
        );
        assert_eq!(hooks_check(DoctorAgent::Codex, &home)["ok"], false);
    }

    #[test]
    fn the_grok_plugin_is_found_anywhere_under_grok_home() {
        let f = Fixture::new();
        let root = f.dirs().grok_home.join("plugins/installed/clax-grok-0.3.0");
        std::fs::create_dir_all(root.join(".grok-plugin")).unwrap();
        std::fs::write(
            root.join(".grok-plugin/plugin.json"),
            r#"{"name": "clax-grok", "version": "0.3.0"}"#,
        )
        .unwrap();
        // A plugin of another name is not ours, and session trees are never walked.
        let other = f.dirs().grok_home.join("plugins/x");
        std::fs::create_dir_all(other.join(".grok-plugin")).unwrap();
        std::fs::write(
            other.join(".grok-plugin/plugin.json"),
            r#"{"name": "x", "version": "9.9.9"}"#,
        )
        .unwrap();
        let session = f.dirs().grok_home.join("sessions/s1/clax-grok");
        std::fs::create_dir_all(session.join(".grok-plugin")).unwrap();
        std::fs::write(
            session.join(".grok-plugin/plugin.json"),
            r#"{"name": "clax-grok", "version": "0.3.0"}"#,
        )
        .unwrap();
        assert_eq!(plugin_roots(DoctorAgent::Grok, &f.dirs()), vec![root]);
    }

    #[test]
    fn grok_hooks_are_expected_and_stand_downs_are_not_grok_or_claude_hooks() {
        let f = Fixture::new();
        let home = Home::at(f.home().join("ax"));
        assert_eq!(
            hooks_check(DoctorAgent::Grok, &home)["ok"],
            false,
            "no grok hook has run"
        );
        assert!(
            claude_copy_check(&home, DoctorAgent::Grok, Some(&f.dirs()))["detail"]
                .as_str()
                .unwrap()
                .contains("has not run"),
        );
        crate::hooklog::append(
            &home,
            "2026-10-01T10:00:00Z standdown mode=hook agent=claude host=grok",
        );
        assert_eq!(
            hooks_check(DoctorAgent::Claude, &home)["ok"],
            false,
            "a stand-down is not a Claude Code hook run"
        );
        let c = claude_copy_check(&home, DoctorAgent::Grok, Some(&f.dirs()));
        assert_eq!(c["ok"], true);
        assert!(
            c["detail"]
                .as_str()
                .unwrap()
                .contains("grok plugin disable clax"),
            "{c}"
        );
    }

    #[test]
    fn the_grok_version_check_warns_below_the_minimum() {
        assert_eq!(grok_version_check(Some("grok 1.0.45"))["ok"], true);
        assert_eq!(
            grok_version_check(Some("grok-build 1.1.0 (abc)"))["ok"],
            true
        );
        assert_eq!(grok_version_check(Some("grok 1.0.44"))["ok"], false);
        assert_eq!(grok_version_check(Some("grok dev"))["ok"], false);
        assert_eq!(grok_version_check(None)["ok"], false);
    }

    const AGY_PLUGIN: &str = ".gemini/config/plugins/clax-antigravity";
    const AGY_MANIFEST: &str = ".antigravity-plugin/plugin.json";
    const AGY_REINSTALL: &str = "reinstall with `clax init --agent antigravity`";

    #[test]
    fn the_installed_plugin_is_found_under_gemini_config() {
        let f = Fixture::new();
        let root = f.plugin(AGY_PLUGIN, AGY_MANIFEST, V, DoctorAgent::Antigravity);
        f.plugin(
            ".gemini/config/plugins/other",
            AGY_MANIFEST,
            V,
            DoctorAgent::Antigravity,
        );
        assert_eq!(
            plugin_roots(DoctorAgent::Antigravity, &f.dirs()),
            vec![root.clone()]
        );
        let (p, found) = plugin_check(DoctorAgent::Antigravity, &f.dirs(), V);
        assert_eq!(p["ok"], true, "{p}");
        assert_eq!(found.as_deref(), Some(root.as_path()));
        let s = skill_check(
            DoctorAgent::Antigravity,
            found.as_deref(),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], true, "{s}");
        assert!(
            s["detail"]
                .as_str()
                .unwrap()
                .ends_with("as this clax, and so are its 4 other skill file(s)"),
            "{s}"
        );
    }

    #[test]
    fn no_antigravity_plugin_names_the_plugins_directory_and_clax_init() {
        let f = Fixture::new();
        let (p, root) = plugin_check(DoctorAgent::Antigravity, &f.dirs(), V);
        assert_eq!(root, None);
        assert_eq!(
            p["detail"],
            format!(
                "no installed Antigravity plugin found in {}; install it with `clax init --agent antigravity`",
                f.home().join(".gemini/config/plugins").display()
            )
        );
        f.write(
            &format!("{AGY_PLUGIN}/{AGY_MANIFEST}"),
            &json!({"name": "clax-antigravity", "version": "0.1.0"}).to_string(),
        );
        let (p, _) = plugin_check(DoctorAgent::Antigravity, &f.dirs(), V);
        assert_eq!(p["ok"], false, "{p}");
        assert!(
            p["detail"]
                .as_str()
                .unwrap()
                .starts_with(&format!("stale plugin: {AGY_REINSTALL}")),
            "{p}"
        );
    }

    #[test]
    fn an_antigravity_skill_with_a_changed_or_missing_reference_is_stale() {
        let f = Fixture::new();
        let root = f.plugin(AGY_PLUGIN, AGY_MANIFEST, V, DoctorAgent::Antigravity);
        let reference = root.join("skills/clax/references/runtime-capabilities.md");
        std::fs::write(&reference, "edited\n").unwrap();
        let s = skill_check(
            DoctorAgent::Antigravity,
            Some(&root),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], false, "{s}");
        assert_eq!(
            s["detail"],
            format!(
                "stale skill: {} differs from the one this clax was built with; {AGY_REINSTALL}",
                reference.display()
            )
        );
        std::fs::remove_file(&reference).unwrap();
        let s = skill_check(
            DoctorAgent::Antigravity,
            Some(&root),
            ClaxTools::tool_count(),
            &built(),
        );
        assert_eq!(s["ok"], false, "{s}");
        assert_eq!(
            s["detail"],
            format!(
                "stale skill: {} is missing; {AGY_REINSTALL}",
                reference.display()
            )
        );
    }

    #[test]
    fn the_agy_version_at_the_minimum_or_newer_passes() {
        for line in ["1.5.18", "1.6.0"] {
            let c = antigravity_version_check(Some(line));
            assert_eq!(c["name"], "antigravity");
            assert_eq!(c["ok"], true, "{c}");
            assert_eq!(c["detail"], format!("agy {line}"));
        }
    }

    #[test]
    fn an_agy_older_than_the_minimum_fails_naming_both_versions() {
        let c = antigravity_version_check(Some("1.5.17"));
        assert_eq!(c["ok"], false, "{c}");
        assert_eq!(
            c["detail"],
            "agy 1.5.17 is older than 1.5.18, the oldest Antigravity CLI Clax is checked against: update agy"
        );
    }

    #[test]
    fn an_agy_version_that_cannot_be_read_fails() {
        let c = antigravity_version_check(Some("agy dev"));
        assert_eq!(c["ok"], false, "{c}");
        assert_eq!(
            c["detail"],
            "`agy --version` printed \"agy dev\", which names no version"
        );
        let c = antigravity_version_check(None);
        assert_eq!(c["ok"], false, "{c}");
        assert_eq!(
            c["detail"],
            "agy is not on PATH, or `agy --version` failed: install the Antigravity CLI"
        );
    }

    fn agy_settings(f: &Fixture, settings: Value) {
        f.write(
            ".gemini/antigravity-cli/settings.json",
            &settings.to_string(),
        );
    }

    #[test]
    fn the_antigravity_permission_rule_present_passes() {
        let f = Fixture::new();
        agy_settings(
            &f,
            json!({"model": "m", "permissions": {"allow": [PERMISSION_RULE]}}),
        );
        let c = antigravity_permissions_check(f.home());
        assert_eq!(c["name"], "antigravity_permissions");
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c.get("warn"), None, "{c}");
        assert_eq!(
            c["detail"],
            format!(
                "{} allows the Clax tools",
                settings_path(f.home()).display()
            )
        );
    }

    #[test]
    fn the_antigravity_permission_rule_missing_is_a_warning_naming_the_rule_the_file_and_clax_init()
    {
        let f = Fixture::new();
        let want = format!(
            "{} does not allow the Clax tools, so Antigravity asks before each call; `{SETUP_COMMAND}` offers to add \"{PERMISSION_RULE}\"",
            settings_path(f.home()).display()
        );
        let c = antigravity_permissions_check(f.home());
        assert_eq!(c["ok"], true, "no settings file: {c}");
        assert_eq!(c["warn"], true, "no settings file: {c}");
        assert_eq!(c["detail"], want);
        agy_settings(&f, json!({"permissions": {"allow": ["mcp(other/*)"]}}));
        let c = antigravity_permissions_check(f.home());
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c["warn"], true, "{c}");
        assert_eq!(c["detail"], want);
    }

    #[test]
    fn the_antigravity_permission_rule_blocked_is_a_warning_naming_the_rules() {
        let f = Fixture::new();
        agy_settings(
            &f,
            json!({"permissions": {
                "allow": [PERMISSION_RULE],
                "ask": ["mcp(*)"],
                "deny": ["mcp(clax-antigravity_clax/delete)"]
            }}),
        );
        let c = antigravity_permissions_check(f.home());
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c["warn"], true, "{c}");
        assert_eq!(
            c["detail"],
            format!(
                "{} has ask or deny rules that override an allow rule for the Clax tools: mcp(*), mcp(clax-antigravity_clax/delete). Remove them, then run `{SETUP_COMMAND}`",
                settings_path(f.home()).display()
            )
        );
    }

    #[test]
    fn antigravity_settings_that_do_not_parse_fail() {
        let f = Fixture::new();
        for text in ["{", r#"{"permissions":{"allow":"x"}}"#] {
            f.write(".gemini/antigravity-cli/settings.json", text);
            let c = antigravity_permissions_check(f.home());
            assert_eq!(c["ok"], false, "{text}: {c}");
            assert_eq!(c.get("warn"), None, "{text}: {c}");
            let d = c["detail"].as_str().unwrap();
            assert!(
                d.starts_with(&format!(
                    "{} could not be read as Antigravity settings (",
                    settings_path(f.home()).display()
                )) && d.ends_with(&format!("fix the file, then run `{SETUP_COMMAND}`")),
                "{d}"
            );
        }
    }

    #[test]
    fn antigravity_sessions_with_their_conversation_ids_pass() {
        let sessions = Ok(vec![
            json!({"id": "s1", "harness": "antigravity", "pid": 10, "harness_session_id": "c1"}),
            // A row no shim registered.
            json!({"id": "s2", "harness": "antigravity", "pid": null, "harness_session_id": null}),
        ]);
        let c = antigravity_sessions_check(&sessions);
        assert_eq!(c["name"], "antigravity_sessions");
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c.get("warn"), None, "{c}");
        assert_eq!(
            c["detail"],
            "every live Antigravity session has its conversation ID"
        );
        let c = antigravity_sessions_check(&Err("no daemon is running".into()));
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(
            c["detail"],
            "no daemon is running, so no session was checked"
        );
    }

    #[test]
    fn an_antigravity_session_without_its_conversation_id_is_a_warning_naming_it() {
        let sessions = Ok(vec![
            json!({"id": "s1", "harness": "antigravity", "pid": 10, "harness_session_id": "c1"}),
            json!({"id": "s3", "harness": "antigravity", "pid": 11, "harness_session_id": null}),
            json!({"id": "s4", "harness": "antigravity", "pid": 12}),
        ]);
        let c = antigravity_sessions_check(&sessions);
        assert_eq!(c["ok"], true, "{c}");
        assert_eq!(c["warn"], true, "{c}");
        let line = |id: &str, pid: u32| {
            format!(
                "session {id} (pid {pid}) has no conversation ID: Antigravity sent its tool calls without one, so every conversation of that agy process shares this session; check that `agy --version` is 1.5.18 or later"
            )
        };
        assert_eq!(
            c["detail"],
            format!("{}\n{}", line("s3", 11), line("s4", 12))
        );
    }

    #[test]
    fn antigravity_stand_downs_are_counted_apart_from_grok_ones() {
        let f = Fixture::new();
        let home = f.clax_home();
        let dirs = f.dirs();
        let c = claude_copy_check(&home, DoctorAgent::Antigravity, Some(&dirs));
        assert_eq!(c["ok"], true);
        assert_eq!(
            c["detail"],
            "the Claude Code plugin has not run in an Antigravity session"
        );
        for line in [
            "2026-11-26T10:00:00Z standdown mode=mcp agent=claude host=antigravity",
            "2026-11-26T10:00:01Z standdown mode=hook agent=claude host=antigravity",
            "2026-11-26T10:00:02Z standdown mode=hook agent=claude host=grok",
            "2026-11-26T10:00:03Z hook agent=antigravity event=stop exit=0 stderr=\"host=antigravity\"",
        ] {
            crate::hooklog::append(&home, line);
        }
        let copy = dirs.antigravity_root.join(".gemini/config/plugins/clax");
        std::fs::create_dir_all(&copy).unwrap();
        let c = claude_copy_check(&home, DoctorAgent::Antigravity, Some(&dirs));
        assert_eq!(c["ok"], true);
        assert_eq!(
            c["detail"],
            "the Claude Code plugin is installed in Antigravity and stood down 2 time(s): clax-antigravity acts instead. `agy plugin uninstall clax` removes the copy"
        );
        let grok = claude_copy_check(&home, DoctorAgent::Grok, Some(&dirs));
        assert!(
            grok["detail"]
                .as_str()
                .unwrap()
                .contains("stood down 1 time(s)"),
            "{grok}"
        );
    }

    #[test]
    fn a_removed_antigravity_copy_is_not_called_installed() {
        let f = Fixture::new();
        let home = f.clax_home();
        let dirs = f.dirs();
        crate::hooklog::append(
            &home,
            "2026-11-26T10:00:00Z standdown mode=hook agent=claude host=antigravity",
        );
        let copy = dirs.antigravity_root.join(".gemini/config/plugins/clax");
        let c = claude_copy_check(&home, DoctorAgent::Antigravity, Some(&dirs));
        assert_eq!(c["ok"], true);
        assert_eq!(
            c["detail"],
            format!(
                "the Claude Code plugin stood down 1 time(s) in Antigravity and is no longer installed there ({} is gone)",
                copy.display()
            )
        );
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, "").unwrap();
        let c = claude_copy_check(&home, DoctorAgent::Antigravity, Some(&dirs));
        assert!(
            c["detail"]
                .as_str()
                .unwrap()
                .contains("no longer installed"),
            "a file is no plugin: {c}"
        );
        let c = claude_copy_check(&home, DoctorAgent::Antigravity, None);
        assert_eq!(
            c["detail"],
            "the Claude Code plugin stood down 1 time(s) in Antigravity; HOME is not set, so whether it is still installed is not known"
        );
    }

    #[test]
    fn antigravity_hooks_are_expected() {
        let f = Fixture::new();
        let home = f.clax_home();
        let c = hooks_check(DoctorAgent::Antigravity, &home);
        assert_eq!(c["ok"], false, "{c}");
        assert_eq!(
            c["detail"],
            format!(
                "no hook has run ({} has no antigravity line); clax-antigravity's hooks run on each turn of a conversation once the plugin is installed",
                home.hooks_log_path().display()
            )
        );
        crate::hooklog::append(
            &home,
            "t1 hook agent=antigravity event=stop exit=0 stderr=\"\"",
        );
        assert_eq!(hooks_check(DoctorAgent::Antigravity, &home)["ok"], true);
    }

    #[test]
    fn no_antigravity_session_says_the_shim_registers_at_the_first_tool_call() {
        let c = mcp_check(DoctorAgent::Antigravity, &Ok(vec![]));
        assert_eq!(c["ok"], false, "{c}");
        assert!(
            c["detail"].as_str().unwrap().ends_with(
                "(it registers a conversation's session at the conversation's first Clax tool call, not when agy starts)"
            ),
            "{c}"
        );
    }

    #[test]
    fn grok_mcp_prints_the_approval_rule() {
        for sessions in [Ok(vec![]), Ok(vec![json!({"id": "s1", "harness": "grok"})])] {
            let c = mcp_check(DoctorAgent::Grok, &sessions);
            assert!(
                c["detail"]
                    .as_str()
                    .unwrap()
                    .contains(r#"allow = ["MCPTool(clax_grok__*)"]"#),
                "{c}"
            );
        }
        let none = mcp_check(DoctorAgent::Grok, &Ok(vec![]));
        assert!(none["detail"].as_str().unwrap().contains("grok mcp list"));
    }

    #[test]
    fn channel_needs_the_manifest_entry_and_reports_the_last_launch() {
        let f = Fixture::new();
        let root = f.plugin(
            "plugins/cache/clax/clax/0.3.0",
            ".claude-plugin/plugin.json",
            "0.3.0",
            DoctorAgent::Claude,
        );
        // Without `channels` in the manifest: failed, says to reinstall.
        let v = channel_check(Some(&root), &f.clax_home());
        assert_eq!(v["ok"], false, "{v}");
        assert!(v["detail"].as_str().unwrap().contains("clax init"), "{v}");
        assert_eq!(channel_check(None, &f.clax_home())["ok"], false);
        // With it, and no channel line: ok, gives the launch command.
        f.write_manifest_channels(&root);
        let v = channel_check(Some(&root), &f.clax_home());
        assert_eq!(v["ok"], true);
        assert!(
            v["detail"]
                .as_str()
                .unwrap()
                .contains("--dangerously-load-development-channels plugin:clax@clax"),
            "{v}"
        );
        // The latest channel line decides the text.
        crate::hooklog::append(
            &f.clax_home(),
            "2026-10-01T10:00:00Z channel agent=claude launch_flag=absent flag=\"\" entry=\"\" parent_pid=1",
        );
        let d = channel_check(Some(&root), &f.clax_home())["detail"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            d.contains("2026-10-01T10:00:00Z") && d.contains("without the channel"),
            "{d}"
        );
        crate::hooklog::append(
            &f.clax_home(),
            "2026-10-01T10:05:00Z channel agent=claude launch_flag=present flag=\"--dangerously-load-development-channels\" entry=\"plugin:clax@clax\" parent_pid=2",
        );
        crate::hooklog::append(
            &f.clax_home(),
            "2026-10-01T10:05:01Z hook agent=claude event=stop bin=/b/clax duration_ms=3 exit=0 stderr=\"\"",
        );
        let d = channel_check(Some(&root), &f.clax_home())["detail"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            d.contains("2026-10-01T10:05:00Z")
                && d.contains("plugin:clax@clax")
                && d.contains("startup screen"),
            "{d}"
        );
    }

    #[test]
    fn a_latest_channel_line_leaves_hooks_ok() {
        let f = Fixture::new();
        let home = f.clax_home();
        crate::hooklog::append(
            &home,
            "t1 hook agent=claude event=stop bin=/b/clax duration_ms=3 exit=0 stderr=\"\"",
        );
        crate::hooklog::append(
            &home,
            "t2 channel agent=claude launch_flag=absent flag=\"\" entry=\"\" parent_pid=1",
        );
        let h = hooks_check(DoctorAgent::Claude, &home);
        assert_eq!(h["ok"], true, "{h}");
        assert!(h["detail"].as_str().unwrap().contains("t2 channel"), "{h}");
    }

    #[test]
    fn feedback_names_each_sessions_watches_and_push() {
        assert_eq!(feedback_check(&Ok(vec![]))["ok"], true);
        assert_eq!(
            feedback_check(&Err("no daemon is running".into()))["ok"],
            false
        );
        let c = feedback_check(&Ok(vec![
            SessionFeedback {
                id: "s1".into(),
                watches: Some(
                    json!({"watches": [{"replies_armed": true}, {"replies_armed": false}]}),
                ),
                push: Some(json!({"tier": "queue", "available": true, "reason": null})),
            },
            SessionFeedback {
                id: "s2".into(),
                watches: Some(json!({"watches": []})),
                push: Some(
                    json!({"tier": null, "available": false, "reason": "Codex session ID unknown, native push disabled"}),
                ),
            },
        ]));
        assert_eq!(c["ok"], true);
        assert_eq!(
            c["detail"],
            "session s1: 2 watch(es), 1 with replies armed; push queue\nsession s2: 0 watch(es), 0 with replies armed; push off: Codex session ID unknown, native push disabled"
        );
        let broken = feedback_check(&Ok(vec![SessionFeedback {
            id: "s3".into(),
            watches: None,
            push: None,
        }]));
        assert_eq!(broken["ok"], false);
    }

    /// A script named clax in `dir` whose --version prints `line`.
    fn fake_clax(dir: &Path, line: &str) -> PathBuf {
        clax_fake_exe::install(&dir.join("clax"), &format!("#!/bin/sh\necho '{line}'\n"))
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn binary_reports_what_the_plugins_run_and_fails_only_when_nothing() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::at(t.path().join("ch"));
        let me = fake_clax(&t.path().join("me"), "clax 0.3.0");
        let other = fake_clax(&t.path().join("other"), "clax 0.2.0");

        let r = crate::plugin_bin::resolve(&home, None, None);
        let v = binary_check(&me, "0.3.0", &r, None);
        assert_eq!(v["ok"], false, "{v}");
        let d = v["detail"].as_str().unwrap();
        assert!(
            d.contains("the plugins run: nothing: the plugin pins no Clax release"),
            "{d}"
        );
        assert!(d.contains("`clax bin set --this`"), "{d}");

        let r = crate::plugin_bin::resolve(&home, None, Some("0.3.0"));
        let v = binary_check(&me, "0.3.0", &r, Some("0.3.0"));
        assert_eq!(v["ok"], true, "{v}");
        let d = v["detail"].as_str().unwrap();
        assert!(
            d.contains("not installed yet") && d.contains("downloads and installs it"),
            "{d}"
        );
        assert!(d.contains("the release the plugin pins: 0.3.0"), "{d}");

        crate::plugin_bin::set(&home, &other).unwrap();
        let r = crate::plugin_bin::resolve(&home, None, Some("0.3.0"));
        let v = binary_check(&me, "0.3.0", &r, Some("0.3.0"));
        assert_eq!(v["ok"], true, "{v}");
        let d = v["detail"].as_str().unwrap();
        assert!(
            d.contains(&format!(
                "the plugins run: {} (clax 0.2.0), from the bin setting",
                other.display()
            )),
            "{d}"
        );
        assert!(
            d.contains("note: the plugins run clax 0.2.0, not this clax 0.3.0"),
            "{d}"
        );

        let r = crate::plugin_bin::resolve(&home, Some(me.to_str().unwrap()), None);
        let v = binary_check(&me, "0.3.0", &r, None);
        assert_eq!(v["ok"], true, "{v}");
        assert!(
            v["detail"].as_str().unwrap().contains("from CLAX_BIN"),
            "{v}"
        );
        assert!(!v["detail"].as_str().unwrap().contains("note:"), "{v}");

        let r = crate::plugin_bin::resolve(&home, Some("/no/such/clax"), None);
        assert_eq!(binary_check(&me, "0.3.0", &r, None)["ok"], false);
    }

    #[test]
    fn upgrade_fails_while_a_failed_upgrade_holds_the_running_daemon_back() {
        let t = tempfile::tempdir().unwrap();
        let home = Home::at(t.path().join("ax"));
        home.ensure_dirs().unwrap();
        let exe = fake_clax(&t.path().join("new"), "clax 0.3.0");
        crate::client::tests::write_hold(&home, "0.3.0", &exe, "it crashed");
        let v = upgrade_check(&home, Some("0.2.0"));
        assert_eq!(v["ok"], false, "{v}");
        let d = v["detail"].as_str().unwrap();
        for s in [
            "keeping clax daemon v0.2.0",
            "to v0.3.0",
            &exe.display().to_string(),
            "not tried again until",
            "why: it crashed",
            "`clax stop`",
        ] {
            assert!(d.contains(s), "{s} in {d}");
        }
        // No daemon, or one that is not older, is not held back.
        assert_eq!(upgrade_check(&home, None)["ok"], true);
        assert_eq!(upgrade_check(&home, Some("0.3.0"))["ok"], true);
    }
}
