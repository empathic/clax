//! Turn metadata attached to agent comments and thread resolutions (GitHub
//! issue #8): repository name, branch, commit SHA, validated GitHub links,
//! dirty-tree flag, and a server-derived `has_trace` indicator.
//!
//! Security and privacy invariants:
//! - Local filesystem paths (`cwd`, `repo_root`, `transcript_path`, `file://`),
//!   credentials, internal/non-GitHub remote hostnames, session IDs, grant IDs,
//!   and install IDs are never accepted or emitted.
//! - `repo_url` and `commit_url` are strictly allow-listed to
//!   `https://github.com/<owner>/<repo>` and
//!   `https://github.com/<owner>/<repo>/commit/<sha>`.
//! - [`read_git_meta`] reads `.git` files directly with bounded I/O, never
//!   spawns subprocesses, never follows `include.path`/`includeIf`, and has a
//!   `wasm32` stub returning `None`.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::gitctx::{GitContext, sanitize_remote};
use crate::text::is_format_char;

/// Maximum encoded size of the `x-clax-turn` HTTP header, in bytes.
pub const TURN_HEADER_MAX_BYTES: usize = 1024;

/// Maximum display length for sanitized `repo` and `branch` strings, in chars.
const MAX_LABEL_CHARS: usize = 120;

/// Maximum bytes read for small git files (`HEAD`, loose refs, `.git`, `commondir`).
#[cfg(not(target_arch = "wasm32"))]
const MAX_SMALL_GIT_FILE: usize = 4 * 1024;

/// Maximum bytes read for `.git/config`.
#[cfg(not(target_arch = "wasm32"))]
const MAX_CONFIG_FILE: usize = 64 * 1024;

/// Maximum bytes read for `.git/packed-refs`.
#[cfg(not(target_arch = "wasm32"))]
const MAX_PACKED_REFS_FILE: usize = 256 * 1024;

/// Maximum ancestor directories walked while searching for `.git`.
#[cfg(not(target_arch = "wasm32"))]
const MAX_WALK_DEPTH: usize = 64;

/// Maximum symbolic ref hops followed from `HEAD`.
#[cfg(not(target_arch = "wasm32"))]
const MAX_SYMREF_HOPS: usize = 4;

/// Sanitized turn metadata attached to an agent comment or thread resolution.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnMeta {
    /// Short display name (`owner/repo` when the remote is GitHub, else the
    /// basename of the repository directory; never a full path or internal host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Checked-out branch name; absent when HEAD is detached or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// HEAD commit SHA (7..=40 lowercase ASCII hex characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Strictly validated `https://github.com/<owner>/<repo>/commit/<sha>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_url: Option<String>,
    /// Strictly validated `https://github.com/<owner>/<repo>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// Whether the working tree had uncommitted changes at capture time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirty: Option<bool>,
    /// True when bounded Toolpath turn steps exist for this turn. Derived on
    /// read by the server; never persisted or accepted from clients.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_trace: bool,
}

impl TurnMeta {
    /// Whether every field is absent / false.
    pub fn is_empty(&self) -> bool {
        self.repo.is_none()
            && self.branch.is_none()
            && self.commit.is_none()
            && self.commit_url.is_none()
            && self.repo_url.is_none()
            && self.dirty.is_none()
            && !self.has_trace
    }

    /// Validates, strips unsafe or non-GitHub fields, clears `has_trace`
    /// (which is always server-derived), and returns `None` when nothing
    /// usable remains.
    pub fn sanitize(self) -> Option<TurnMeta> {
        let mut commit = self
            .commit
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .filter(|s| is_valid_commit_sha(s));

        // Strictly validate any supplied GitHub URLs.
        let mut slug = self.repo_url.as_deref().and_then(parse_github_repo_url);
        if let Some(cu) = self.commit_url.as_deref()
            && let Some((cu_slug, cu_sha)) = parse_github_commit_url(cu)
        {
            if slug.is_none() {
                slug = Some(cu_slug);
            }
            if commit.is_none() {
                commit = Some(cu_sha);
            }
        }

        let repo_url = slug.as_deref().and_then(github_repo_url);
        let commit_url = match (slug.as_deref(), commit.as_deref()) {
            (Some(s), Some(sha)) => github_commit_url(s, sha),
            _ => None,
        };

        let repo = self
            .repo
            .as_deref()
            .and_then(sanitize_repo_label)
            .or_else(|| slug.clone());
        let branch = self.branch.as_deref().and_then(sanitize_branch_label);

        let cleaned = TurnMeta {
            repo,
            branch,
            commit,
            commit_url,
            repo_url,
            dirty: self.dirty,
            has_trace: false,
        };
        (!cleaned.is_empty()).then_some(cleaned)
    }

    /// Derives sanitized [`TurnMeta`] from a validated [`GitContext`] without
    /// leaking `repo_root`, credentials, or non-GitHub remote hostnames.
    pub fn from_git_context(ctx: &GitContext) -> Option<TurnMeta> {
        let slug = ctx.remote_url.as_deref().and_then(github_slug);
        let repo = slug
            .clone()
            .or_else(|| repo_basename(Path::new(&ctx.repo_root)));
        let commit = ctx
            .head
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|h| is_valid_commit_sha(h));
        let repo_url = slug.as_deref().and_then(github_repo_url);
        let commit_url = match (slug.as_deref(), commit.as_deref()) {
            (Some(s), Some(sha)) => github_commit_url(s, sha),
            _ => None,
        };
        TurnMeta {
            repo,
            branch: ctx.branch.clone(),
            commit,
            commit_url,
            repo_url,
            dirty: Some(ctx.dirty),
            has_trace: false,
        }
        .sanitize()
    }
}

/// Visibility of external context (repository, branch, commit links, and
/// bounded Toolpath turn snippets) on an artifact's threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExternalInfo {
    /// Local daemon: visible; hosted (`clax.dev`): hidden.
    #[default]
    Default,
    /// Explicitly visible in both local and hosted modes.
    On,
    /// Explicitly hidden in both local and hosted modes.
    Off,
}

impl ExternalInfo {
    /// Parses a stored database value (`default`, `on`, `off`), falling back to
    /// [`ExternalInfo::Default`] for unknown values.
    pub fn parse_db(s: &str) -> ExternalInfo {
        match s {
            "on" => ExternalInfo::On,
            "off" => ExternalInfo::Off,
            _ => ExternalInfo::Default,
        }
    }

    /// Encodes as the database column value (`default`, `on`, or `off`).
    pub fn as_db_str(self) -> &'static str {
        match self {
            ExternalInfo::Default => "default",
            ExternalInfo::On => "on",
            ExternalInfo::Off => "off",
        }
    }

    /// Converts an explicit boolean toggle into [`ExternalInfo::On`] or
    /// [`ExternalInfo::Off`].
    pub fn from_bool(on: bool) -> ExternalInfo {
        if on {
            ExternalInfo::On
        } else {
            ExternalInfo::Off
        }
    }

    /// Effective visibility given whether the server is in hosted mode.
    pub fn is_visible(self, hosted: bool) -> bool {
        match self {
            ExternalInfo::Default => !hosted,
            ExternalInfo::On => true,
            ExternalInfo::Off => false,
        }
    }
}

/// Encodes `meta` as base64url (no padding) JSON suitable for `x-clax-turn`.
/// Returns `None` when sanitization leaves nothing or the encoded value
/// exceeds [`TURN_HEADER_MAX_BYTES`].
pub fn encode_turn_header(meta: &TurnMeta) -> Option<String> {
    let cleaned = meta.clone().sanitize()?;
    let json = serde_json::to_vec(&cleaned).ok()?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
    (encoded.len() <= TURN_HEADER_MAX_BYTES).then_some(encoded)
}

/// Decodes and sanitizes a `x-clax-turn` header value. Any oversized,
/// malformed, or empty header silently yields `None` and never fails a request.
pub fn decode_turn_header(raw: &str) -> Option<TurnMeta> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > TURN_HEADER_MAX_BYTES {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .ok()?;
    let parsed: TurnMeta = serde_json::from_slice(&bytes).ok()?;
    parsed.sanitize()
}

/// True when `sha` is 7..=40 lowercase ASCII hexadecimal digits.
pub fn is_valid_commit_sha(sha: &str) -> bool {
    (7..=40).contains(&sha.len())
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validates a GitHub repository owner segment: 1..=39 ASCII alphanumerics or
/// `-`, no leading/trailing `-`, no consecutive `--`.
fn is_valid_github_owner(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=39).contains(&b.len())
        && !b.starts_with(b"-")
        && !b.ends_with(b"-")
        && !s.contains("--")
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

/// Validates a GitHub repository name segment: 1..=100 ASCII alphanumerics,
/// `.`, `_`, or `-`, and neither `.` nor `..`.
fn is_valid_github_repo(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=100).contains(&b.len())
        && s != "."
        && s != ".."
        && !s.contains("..")
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'.' | b'_' | b'-'))
}

/// Extracts `<owner>/<repo>` from a `github.com` remote URL (HTTPS, HTTP,
/// `ssh://`, `git://`, or SCP-like `git@github.com:owner/repo.git`).
///
/// Rejects every non-`github.com` host (including lookalikes, enterprise
/// GitHub, GitLab, Bitbucket, `file://`, `javascript:`, paths with extra
/// segments, queries, fragments, or non-standard ports).
pub fn github_slug(remote: &str) -> Option<String> {
    if remote.chars().any(|c| c.is_control() || is_format_char(c)) {
        return None;
    }
    let trimmed = remote.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    // Reject queries or fragments before sanitizing so caller-provided URLs
    // with `?` or `#` are never quietly accepted as repo URLs.
    if trimmed.contains('?') || trimmed.contains('#') {
        return None;
    }
    // Strip credentials (if any) via `sanitize_remote`.
    let cleaned = sanitize_remote(trimmed);
    let path = if let Some(rest) = cleaned.strip_prefix("https://") {
        rest.strip_prefix("github.com/")?
    } else if let Some(rest) = cleaned.strip_prefix("http://") {
        rest.strip_prefix("github.com/")?
    } else if let Some(rest) = cleaned.strip_prefix("git://") {
        rest.strip_prefix("github.com/")?
    } else if let Some(rest) = cleaned.strip_prefix("ssh://") {
        let host_and_path = rest.strip_prefix("git@").unwrap_or(rest);
        host_and_path
            .strip_prefix("github.com/")
            .or_else(|| host_and_path.strip_prefix("github.com:22/"))?
    } else if let Some(rest) = cleaned.strip_prefix("git@github.com:") {
        rest
    } else {
        return None;
    };

    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Parses a strictly validated `https://github.com/<owner>/<repo>` URL into
/// its `<owner>/<repo>` slug.
fn parse_github_repo_url(url: &str) -> Option<String> {
    if url.chars().any(|c| c.is_control() || is_format_char(c)) {
        return None;
    }
    let trimmed = url.trim();
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let rest = trimmed.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Parses a strictly validated `https://github.com/<owner>/<repo>/commit/<sha>`
/// URL into `(slug, sha)`.
fn parse_github_commit_url(url: &str) -> Option<(String, String)> {
    if url.chars().any(|c| c.is_control() || is_format_char(c)) {
        return None;
    }
    let trimmed = url.trim();
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let rest = trimmed.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let kind = parts.next()?;
    let sha = parts.next()?;
    if parts.next().is_some() || kind != "commit" {
        return None;
    }
    if !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    let sha = sha.to_ascii_lowercase();
    if !is_valid_commit_sha(&sha) {
        return None;
    }
    Some((format!("{owner}/{repo}"), sha))
}

/// Builds a strictly validated `https://github.com/<owner>/<repo>` URL from a
/// `<owner>/<repo>` slug.
pub fn github_repo_url(slug: &str) -> Option<String> {
    let mut parts = slug.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() || !is_valid_github_owner(owner) || !is_valid_github_repo(repo) {
        return None;
    }
    Some(format!("https://github.com/{owner}/{repo}"))
}

/// Builds a strictly validated `https://github.com/<owner>/<repo>/commit/<sha>`
/// URL from a `<owner>/<repo>` slug and commit SHA.
pub fn github_commit_url(slug: &str, sha: &str) -> Option<String> {
    let repo_url = github_repo_url(slug)?;
    let sha = sha.to_ascii_lowercase();
    if !is_valid_commit_sha(&sha) {
        return None;
    }
    Some(format!("{repo_url}/commit/{sha}"))
}

/// Cleans a `repo` display label: strips control and format characters, caps
/// length, and rejects URLs, local paths, traversal segments, and credentials.
fn sanitize_repo_label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .take(MAX_LABEL_CHARS)
        .collect();
    let s = cleaned.trim();
    if s.is_empty()
        || s.starts_with(['/', '\\', '~', '.'])
        || s.ends_with(['/', '\\'])
        || s.contains("://")
        || s.contains("..")
        || s.contains(['\\', '@', '?', '#', ':'])
    {
        return None;
    }
    // Allow either a single basename (`clax`) or `owner/repo` (at most one `/`).
    let mut parts = s.split('/');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    if let Some(second) = parts.next()
        && (second.is_empty() || parts.next().is_some())
    {
        return None;
    }
    Some(s.to_string())
}

/// Cleans a `branch` display label: strips control and format characters and
/// caps length.
fn sanitize_branch_label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .take(MAX_LABEL_CHARS)
        .collect();
    let s = cleaned.trim();
    if s.is_empty() || s.contains("..") || s.starts_with('/') || s.ends_with('/') {
        return None;
    }
    Some(s.to_string())
}

/// Extracts a safe basename from a repository directory path.
fn repo_basename(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    sanitize_repo_label(name)
}

/// Parsed content of a `.git/HEAD` (or loose symbolic ref) file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadRef {
    /// A symbolic reference, e.g. `refs/heads/main`.
    SymRef(String),
    /// A detached HEAD commit SHA (lowercase hex).
    Detached(String),
}

/// Checks that a relative git ref path (such as `refs/heads/main`) cannot
/// escape `.git/`.
fn is_safe_ref_path(r: &str) -> bool {
    r.starts_with("refs/")
        && !r.contains("..")
        && !r.contains('\\')
        && !r.contains('\0')
        && !r.starts_with('/')
        && !r.ends_with('/')
        && !r.chars().any(|c| c.is_control() || is_format_char(c))
}

/// Parses `.git/HEAD` (or a loose ref file) into a [`HeadRef`].
pub fn parse_git_head(content: &str) -> Option<HeadRef> {
    let line = content.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    if let Some(target) = line.strip_prefix("ref:") {
        let target = target.trim();
        return is_safe_ref_path(target).then(|| HeadRef::SymRef(target.to_string()));
    }
    let sha = line.to_ascii_lowercase();
    is_valid_commit_sha(&sha).then_some(HeadRef::Detached(sha))
}

/// Looks up `ref_name` in `.git/packed-refs` text.
pub fn parse_packed_refs(content: &str, ref_name: &str) -> Option<String> {
    if !is_safe_ref_path(ref_name) {
        return None;
    }
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(sha) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if name == ref_name {
            let sha = sha.to_ascii_lowercase();
            if is_valid_commit_sha(&sha) {
                return Some(sha);
            }
        }
    }
    None
}

/// Parses `.git/config` text for a remote URL, preferring `[remote "origin"]`
/// and falling back to the first `[remote "..."]` section with a `url`. Never
/// follows `include.path` or `includeIf`.
pub fn parse_git_config_remote(content: &str) -> Option<String> {
    let mut current_remote: Option<String> = None;
    let mut first_url: Option<String> = None;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            current_remote = parse_remote_section_header(line);
            continue;
        }
        let Some(remote_name) = &current_remote else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let value = parse_ini_value(value);
        if value.is_empty() {
            continue;
        }
        if remote_name == "origin" {
            return Some(value);
        }
        if first_url.is_none() {
            first_url = Some(value);
        }
    }
    first_url
}

/// Extracts `<name>` from `[remote "<name>"]`; returns `None` for any other
/// section (including `include` and `includeIf`).
fn parse_remote_section_header(line: &str) -> Option<String> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?.trim();
    let (section, rest) = inner.split_once(char::is_whitespace)?;
    if !section.eq_ignore_ascii_case("remote") {
        return None;
    }
    let rest = rest.trim();
    let quoted = rest.strip_prefix('"')?.strip_suffix('"')?;
    (!quoted.is_empty()).then(|| quoted.to_string())
}

/// Trims an INI value, stripping optional surrounding double quotes and
/// unquoted trailing `#`/`;` comments.
fn parse_ini_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut out = String::with_capacity(rest.len());
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                }
                '"' => break,
                _ => out.push(c),
            }
        }
        return out.trim().to_string();
    }
    let without_comment = trimmed.split(['#', ';']).next().unwrap_or(trimmed).trim();
    without_comment.to_string()
}

/// Reads sanitized [`TurnMeta`] directly from `.git` metadata walking up from
/// `cwd`, with bounded I/O and no subprocesses. Returns `None` outside a git
/// repository, on malformed metadata, or on `wasm32`.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_git_meta(cwd: &Path) -> Option<TurnMeta> {
    let mut dir = cwd;
    for _ in 0..MAX_WALK_DEPTH {
        let dot_git = dir.join(".git");
        let meta = std::fs::symlink_metadata(&dot_git).ok();
        let Some(meta) = meta else {
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent;
            continue;
        };

        let git_dir = if meta.is_dir() {
            dot_git
        } else if meta.is_file() {
            let text = read_capped_file(&dot_git, MAX_SMALL_GIT_FILE)?;
            let line = text.lines().next()?.trim();
            let target = line.strip_prefix("gitdir:")?.trim();
            if target.is_empty() || target.contains('\0') {
                return None;
            }
            let p = Path::new(target);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                dir.join(p)
            }
        } else {
            // Symlink or special file: try stat-checking whether it's a dir.
            if std::fs::metadata(&dot_git).ok().is_some_and(|m| m.is_dir()) {
                dot_git
            } else {
                let Some(parent) = dir.parent() else {
                    break;
                };
                dir = parent;
                continue;
            }
        };

        let common_dir = read_capped_file(&git_dir.join("commondir"), MAX_SMALL_GIT_FILE)
            .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
            .filter(|l| !l.is_empty() && !l.contains('\0'))
            .map(|l| {
                let p = Path::new(&l);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    git_dir.join(p)
                }
            })
            .and_then(|p| std::fs::canonicalize(&p).ok())
            .unwrap_or_else(|| git_dir.clone());

        let (branch, commit) = resolve_head(&git_dir, &common_dir);

        let remote_url = read_capped_file(&common_dir.join("config"), MAX_CONFIG_FILE)
            .and_then(|cfg| parse_git_config_remote(&cfg));
        let slug = remote_url.as_deref().and_then(github_slug);
        let repo_url = slug.as_deref().and_then(github_repo_url);
        let commit_url = match (slug.as_deref(), commit.as_deref()) {
            (Some(s), Some(sha)) => github_commit_url(s, sha),
            _ => None,
        };

        let repo = slug.or_else(|| {
            if common_dir.file_name().is_some_and(|n| n == ".git") {
                common_dir.parent().and_then(repo_basename)
            } else {
                repo_basename(dir)
            }
        });

        return TurnMeta {
            repo,
            branch,
            commit,
            commit_url,
            repo_url,
            dirty: None,
            has_trace: false,
        }
        .sanitize();
    }
    None
}

/// `wasm32` stub: no local filesystem exists on Workers.
#[cfg(target_arch = "wasm32")]
pub fn read_git_meta(_cwd: &Path) -> Option<TurnMeta> {
    None
}

/// Follows `HEAD` through up to [`MAX_SYMREF_HOPS`] symbolic references, then
/// falls back to `packed-refs`. Returns `(branch, commit)`.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_head(git_dir: &Path, common_dir: &Path) -> (Option<String>, Option<String>) {
    let Some(mut content) = read_capped_file(&git_dir.join("HEAD"), MAX_SMALL_GIT_FILE) else {
        return (None, None);
    };
    let mut branch: Option<String> = None;
    for _ in 0..MAX_SYMREF_HOPS {
        match parse_git_head(&content) {
            Some(HeadRef::Detached(sha)) => return (branch, Some(sha)),
            Some(HeadRef::SymRef(ref_path)) => {
                if branch.is_none()
                    && let Some(b) = ref_path.strip_prefix("refs/heads/")
                {
                    branch = Some(b.to_string());
                }
                if let Some(next) = read_capped_file(&git_dir.join(&ref_path), MAX_SMALL_GIT_FILE)
                    .or_else(|| {
                        (common_dir != git_dir)
                            .then(|| {
                                read_capped_file(&common_dir.join(&ref_path), MAX_SMALL_GIT_FILE)
                            })
                            .flatten()
                    })
                {
                    content = next;
                    continue;
                }
                let commit =
                    read_capped_file(&common_dir.join("packed-refs"), MAX_PACKED_REFS_FILE)
                        .and_then(|packed| parse_packed_refs(&packed, &ref_path));
                return (branch, commit);
            }
            None => return (branch, None),
        }
    }
    (branch, None)
}

/// Reads a regular file up to `max_bytes`, returning `None` for missing files,
/// non-regular files (such as FIFOs or directories), or unreadable bytes.
#[cfg(not(target_arch = "wasm32"))]
fn read_capped_file(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read as _;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn github_slug_accepts_canonical_remotes_and_rejects_everything_else() {
        for (input, want) in [
            (
                "https://github.com/empathic/clax.git",
                Some("empathic/clax"),
            ),
            ("https://github.com/empathic/clax", Some("empathic/clax")),
            ("https://github.com/empathic/clax/", Some("empathic/clax")),
            ("http://github.com/empathic/clax.git", Some("empathic/clax")),
            ("git@github.com:empathic/clax.git", Some("empathic/clax")),
            ("git@github.com:empathic/clax", Some("empathic/clax")),
            (
                "ssh://git@github.com/empathic/clax.git",
                Some("empathic/clax"),
            ),
            (
                "ssh://git@github.com:22/empathic/clax.git",
                Some("empathic/clax"),
            ),
            (
                "https://ghp_secret@github.com/empathic/clax.git",
                Some("empathic/clax"),
            ),
            (
                "https://user:pass@github.com/empathic/clax.git",
                Some("empathic/clax"),
            ),
            (
                "git://github.com/empathic/my.repo_1.git",
                Some("empathic/my.repo_1"),
            ),
        ] {
            assert_eq!(github_slug(input).as_deref(), want, "input={input}");
        }

        for bad in [
            "",
            "javascript:alert(1)",
            "file:///Users/alice/clax",
            "https://gitlab.com/empathic/clax.git",
            "https://git.corp.internal/empathic/clax.git",
            "git@bitbucket.org:empathic/clax.git",
            "https://github.com.evil.com/empathic/clax.git",
            "https://evil.com/github.com/empathic/clax.git",
            "https://github.com:8443/empathic/clax.git",
            "https://github.com/empathic/clax/extra",
            "https://github.com/empathic/..",
            "https://github.com/empathic/clax?token=1",
            "https://github.com/empathic/clax#frag",
            "https://github.com/-bad/clax",
            "https://github.com/bad--owner/clax",
            "https://github.com/empathic/clax\n",
        ] {
            assert_eq!(github_slug(bad), None, "must reject {bad:?}");
        }
    }

    #[test]
    fn commit_sha_and_url_builders_enforce_allow_list() {
        assert!(is_valid_commit_sha("abcdef0"));
        assert!(is_valid_commit_sha(SHA));
        assert!(!is_valid_commit_sha("abcde0")); // 6 chars
        assert!(!is_valid_commit_sha("ABCDEF0")); // uppercase
        assert!(!is_valid_commit_sha(&"a".repeat(41)));
        assert!(!is_valid_commit_sha("abcdefg"));

        assert_eq!(
            github_repo_url("empathic/clax").as_deref(),
            Some("https://github.com/empathic/clax")
        );
        assert_eq!(
            github_commit_url("empathic/clax", SHA).as_deref(),
            Some(
                "https://github.com/empathic/clax/commit/0123456789abcdef0123456789abcdef01234567"
            )
        );
        assert_eq!(github_repo_url("empathic/clax/extra"), None);
        assert_eq!(github_commit_url("empathic/clax", "not-a-sha"), None);
    }

    #[test]
    fn sanitize_strips_unsafe_urls_control_chars_and_forged_has_trace() {
        let dirty = TurnMeta {
            repo: Some("empathic/clax\u{202E}\n".into()),
            branch: Some("fix/ws-11\u{200B}".into()),
            commit: Some("ABCDEF0123".into()),
            commit_url: Some("javascript:alert(1)".into()),
            repo_url: Some("https://evil.example/empathic/clax".into()),
            dirty: Some(true),
            has_trace: true,
        };
        let cleaned = dirty.sanitize().expect("usable fields remain");
        assert_eq!(cleaned.repo.as_deref(), Some("empathic/clax"));
        assert_eq!(cleaned.branch.as_deref(), Some("fix/ws-11"));
        assert_eq!(cleaned.commit.as_deref(), Some("abcdef0123"));
        assert_eq!(cleaned.repo_url, None);
        assert_eq!(cleaned.commit_url, None);
        assert_eq!(cleaned.dirty, Some(true));
        assert!(!cleaned.has_trace, "has_trace is never accepted from input");

        // Local paths in repo are rejected.
        let path_only = TurnMeta {
            repo: Some("/Users/alice/secret/repo".into()),
            ..Default::default()
        };
        assert_eq!(path_only.sanitize(), None);
    }

    #[test]
    fn header_round_trip_and_size_bound() {
        let meta = TurnMeta {
            repo: Some("empathic/clax".into()),
            branch: Some("main".into()),
            commit: Some(SHA.into()),
            commit_url: github_commit_url("empathic/clax", SHA),
            repo_url: github_repo_url("empathic/clax"),
            dirty: Some(false),
            has_trace: false,
        };
        let encoded = encode_turn_header(&meta).expect("encodes");
        assert!(encoded.len() <= TURN_HEADER_MAX_BYTES);
        assert_eq!(decode_turn_header(&encoded), Some(meta));

        assert_eq!(decode_turn_header(""), None);
        assert_eq!(decode_turn_header("not-base64!!!"), None);
        assert_eq!(
            decode_turn_header(&"A".repeat(TURN_HEADER_MAX_BYTES + 1)),
            None
        );
    }

    #[test]
    fn from_git_context_strips_paths_and_non_github_remotes() {
        let gh = GitContext {
            repo_root: "/Users/alice/work/clax".into(),
            remote: Some("origin".into()),
            remote_url: Some("https://github.com/empathic/clax.git".into()),
            branch: Some("main".into()),
            head: Some(SHA.into()),
            dirty: true,
            diff_sha256: None,
            diff_bytes: None,
            diff_truncated: false,
            diff_unavailable: false,
            untracked: 0,
            captured_at: "2026-12-07T00:00:00Z".into(),
        };
        let meta = TurnMeta::from_git_context(&gh).expect("github meta");
        assert_eq!(meta.repo.as_deref(), Some("empathic/clax"));
        assert_eq!(
            meta.repo_url.as_deref(),
            Some("https://github.com/empathic/clax")
        );
        assert_eq!(
            meta.commit_url.as_deref(),
            Some(
                "https://github.com/empathic/clax/commit/0123456789abcdef0123456789abcdef01234567"
            )
        );
        assert_eq!(meta.dirty, Some(true));

        let corp = GitContext {
            remote_url: Some("https://git.corp.internal/team/secret.git".into()),
            ..gh
        };
        let meta = TurnMeta::from_git_context(&corp).expect("corp meta");
        assert_eq!(meta.repo.as_deref(), Some("clax"));
        assert_eq!(meta.repo_url, None);
        assert_eq!(meta.commit_url, None);
        assert!(
            !serde_json::to_string(&meta)
                .unwrap()
                .contains("corp.internal")
        );
        assert!(
            !serde_json::to_string(&meta)
                .unwrap()
                .contains("/Users/alice")
        );
    }

    #[test]
    fn parse_head_packed_refs_and_config() {
        assert_eq!(
            parse_git_head("ref: refs/heads/fix/ws-11\n"),
            Some(HeadRef::SymRef("refs/heads/fix/ws-11".into()))
        );
        assert_eq!(
            parse_git_head(&format!("{SHA}\n")),
            Some(HeadRef::Detached(SHA.into()))
        );
        assert_eq!(parse_git_head("ref: ../../../etc/passwd\n"), None);
        assert_eq!(parse_git_head("ref: /etc/passwd\n"), None);

        let packed = format!(
            "# pack-refs with: peeled fully-peeled sorted\n\
             {SHA} refs/heads/main\n\
             ^1111111111111111111111111111111111111111\n"
        );
        assert_eq!(
            parse_packed_refs(&packed, "refs/heads/main").as_deref(),
            Some(SHA)
        );
        assert_eq!(parse_packed_refs(&packed, "refs/heads/other"), None);

        let cfg = r#"
[include]
    path = /etc/passwd
[remote "upstream"]
    url = https://github.com/other/repo.git
[remote "origin"]
    url = git@github.com:empathic/clax.git
"#;
        assert_eq!(
            parse_git_config_remote(cfg).as_deref(),
            Some("git@github.com:empathic/clax.git")
        );

        let fallback_cfg = r#"
[remote "upstream"]
    url = "https://github.com/empathic/clax.git"
"#;
        assert_eq!(
            parse_git_config_remote(fallback_cfg).as_deref(),
            Some("https://github.com/empathic/clax.git")
        );
    }

    #[test]
    fn external_info_defaults_by_mode() {
        assert!(ExternalInfo::Default.is_visible(false));
        assert!(!ExternalInfo::Default.is_visible(true));
        assert!(ExternalInfo::On.is_visible(true));
        assert!(ExternalInfo::On.is_visible(false));
        assert!(!ExternalInfo::Off.is_visible(false));
        assert!(!ExternalInfo::Off.is_visible(true));
        assert_eq!(ExternalInfo::parse_db("on"), ExternalInfo::On);
        assert_eq!(ExternalInfo::parse_db("off"), ExternalInfo::Off);
        assert_eq!(ExternalInfo::parse_db("default"), ExternalInfo::Default);
        assert_eq!(ExternalInfo::parse_db("unknown"), ExternalInfo::Default);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn read_git_meta_handles_loose_packed_detached_unborn_and_worktree() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Loose ref + GitHub origin.
        let repo = dir.path().join("my-repo");
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(repo.join(".git/refs/heads/main"), format!("{SHA}\n")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/empathic/clax.git\n",
        )
        .unwrap();
        let nested = repo.join("crates/sub");
        std::fs::create_dir_all(&nested).unwrap();

        let meta = read_git_meta(&nested).expect("loose ref meta");
        assert_eq!(meta.repo.as_deref(), Some("empathic/clax"));
        assert_eq!(meta.branch.as_deref(), Some("main"));
        assert_eq!(meta.commit.as_deref(), Some(SHA));
        assert_eq!(
            meta.commit_url.as_deref(),
            Some(
                "https://github.com/empathic/clax/commit/0123456789abcdef0123456789abcdef01234567"
            )
        );

        // 2. Packed ref when loose ref is absent.
        std::fs::remove_file(repo.join(".git/refs/heads/main")).unwrap();
        std::fs::write(
            repo.join(".git/packed-refs"),
            format!("{SHA} refs/heads/main\n"),
        )
        .unwrap();
        let meta = read_git_meta(&repo).expect("packed ref meta");
        assert_eq!(meta.commit.as_deref(), Some(SHA));

        // 3. Detached HEAD.
        std::fs::write(repo.join(".git/HEAD"), format!("{SHA}\n")).unwrap();
        let meta = read_git_meta(&repo).expect("detached meta");
        assert_eq!(meta.branch, None);
        assert_eq!(meta.commit.as_deref(), Some(SHA));

        // 4. Unborn branch (no loose ref, not in packed-refs).
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/unborn\n").unwrap();
        let meta = read_git_meta(&repo).expect("unborn meta");
        assert_eq!(meta.branch.as_deref(), Some("unborn"));
        assert_eq!(meta.commit, None);
        assert_eq!(meta.commit_url, None);
        assert_eq!(
            meta.repo_url.as_deref(),
            Some("https://github.com/empathic/clax")
        );

        // 5. Worktree `.git` file + `commondir`.
        let wt_git = repo.join(".git/worktrees/wt1");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        let wt = dir.path().join("wt1");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        let meta = read_git_meta(&wt).expect("worktree meta");
        assert_eq!(meta.repo.as_deref(), Some("empathic/clax"));
        assert_eq!(meta.branch.as_deref(), Some("main"));
        assert_eq!(meta.commit.as_deref(), Some(SHA));

        // 6. Malicious HEAD traversal does not crash or escape.
        let evil = dir.path().join("evil");
        std::fs::create_dir_all(evil.join(".git")).unwrap();
        std::fs::write(evil.join(".git/HEAD"), "ref: ../../secret\n").unwrap();
        let meta = read_git_meta(&evil).expect("basename only");
        assert_eq!(meta.repo.as_deref(), Some("evil"));
        assert_eq!(meta.branch, None);
        assert_eq!(meta.commit, None);
    }
}
