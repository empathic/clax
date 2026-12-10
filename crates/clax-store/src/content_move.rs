//! Moving an artifact's versions from the home's files
//! (`artifacts/<id>/versions/`) into git (`repos.db`), artifact by
//! artifact ([`crate::native_content`]). The daemon moves every artifact
//! still in files once its store is open ([`Store::move_all_content`]);
//! `clax doctor` reports each artifact's store and every move that failed
//! ([`Store::content_moves`]); `clax content cleanup` removes the old files
//! of moved artifacts ([`Store::cleanup_moved_content`]).
//!
//! One artifact's move, under its content lock, so no version is written
//! meanwhile:
//!
//! 1. A staging repository `m-<id>` a crashed move left is deleted.
//! 2. Each version row is checked against its files: each recorded file's
//!    size and SHA-256 against its bytes, and the row's `content_sha256`
//!    against the manifest hash of its files (for a version with a root
//!    `clax.json`, written before that hash left it out, the hash
//!    counting it). A version whose directory is
//!    absent (its content lost before) stays absent.
//! 3. Each present version is written, oldest first, into `m-<id>` through
//!    `GitContent` (on a view of the host that names `a-<id>` `m-<id>`), as
//!    a publish of it would have been committed: its note, its publisher
//!    and agent ([`Store::publisher_meta`] of its person and session), its
//!    step mark, at its `created_at`. A fork's first version, when its
//!    source is already in git with the forked version and each of its
//!    files holds the bytes the source's does, is `GitContent`'s fork (the
//!    source's history up to that version); otherwise (an artifact made
//!    with `forked_from` and files of its own among them) a first commit
//!    of its own files whose note names the source.
//!    A candidate's branch (`crate::candidates`) is kept beside the home's
//!    assets whatever the store of versions
//!    (`clax_core::content::branch`), so the move neither reads nor
//!    copies it: a candidate dropped, settled or proposed meanwhile is
//!    the same before and after the move, and its acceptance takes the
//!    content lock the move holds.
//! 4. Every version is verified: `m-<id>` has a tag for exactly the
//!    versions present in files, and each recorded file read back from it
//!    has the bytes the files have. A mismatch in 2 or 4 deletes `m-<id>`
//!    and records the failure; the artifact stays in files.
//! 5. One `repos.db` transaction renames `m-<id>` to `a-<id>`: from then on
//!    the artifact is in git.
//! 6. `content_moves` records the move and `versions/MOVED` says what the
//!    old files are. A move that finds `a-<id>` already there does only
//!    this, so a crash between 5 and 6 is finished by the next move:
//!    [`Store::content_to_move`] lists an artifact in git whose old files
//!    are there and whose move is not recorded.
//!
//! A crash at any point leaves the artifact wholly in files (before 5) or
//! wholly in git (after it). Nothing here deletes a version file; only
//! [`Store::cleanup_moved_content`], which the person runs, does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use clax_content_git::GitContent;
use clax_core::content::{ContentStore, NewFile, VersionMeta, VersionWrite};
use clax_core::{ArtifactId, CoreError, Result};
use clax_git::versions::{repo_name, version_of_tag_ref};
use clax_git::{Repo, RepoHost};
use rusqlite::params;

use crate::Store;
use crate::native_content::{NativeContent, committer, staging_name};
use crate::repos::{SqliteHost, SqliteRepo};

/// The note a moved artifact's old `versions/` directory carries.
pub const MOVED_NOTE: &str = "MOVED";

/// Where an artifact's move stands, as `content_moves` records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentMove {
    pub artifact_id: String,
    /// When the move was last tried.
    pub tried_at: String,
    /// When it moved; `None` while it has not.
    pub moved_at: Option<String>,
    /// How many versions it moved.
    pub versions: Option<u32>,
    /// Why the last try failed, while it has not moved.
    pub failure: Option<String>,
}

/// What one artifact's move did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moved {
    /// Its versions moved into git: how many.
    Moved(u32),
    /// It was in git already (a crash after the switch was finished).
    InGit,
    /// It has no versions in files (a new artifact, or none at all).
    NotInFiles,
    /// A version did not verify: the artifact stays in files, and why.
    Failed(String),
}

/// The steps of a move ([module docs](self)), after each of which a test
/// may stop it as a crash would ([`Store::move_content_stopping`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStep {
    /// The staging repository is cleared.
    Cleared,
    /// Version `n` is written into it.
    Wrote(u32),
    /// Every version is verified.
    Verified,
    /// It is renamed to the artifact's repository.
    Switched,
}

/// The error a stopped move answers.
fn stopped(step: MoveStep) -> CoreError {
    CoreError::Io(std::io::Error::other(format!(
        "the move stopped after {step:?}"
    )))
}

/// The host seen by a move: the artifact's repository `a-<id>` is its
/// staging repository `m-<id>`; every other name is itself.
#[derive(Clone)]
struct Staging {
    host: SqliteHost,
    real: String,
    staged: String,
}

impl Staging {
    fn map<'a>(&'a self, name: &'a str) -> &'a str {
        if name == self.real {
            &self.staged
        } else {
            name
        }
    }
}

impl RepoHost for Staging {
    type Repo = SqliteRepo;

    async fn open(&self, name: &str) -> clax_git::Result<Option<SqliteRepo>> {
        self.host.open(self.map(name)).await
    }

    async fn create(&self, name: &str) -> clax_git::Result<()> {
        self.host.create(self.map(name)).await
    }

    async fn fork(&self, from: &str, to: &str) -> clax_git::Result<()> {
        self.host.fork(self.map(from), self.map(to)).await
    }

    async fn delete(&self, name: &str) -> clax_git::Result<()> {
        self.host.delete(self.map(name)).await
    }

    fn can_prune(&self) -> bool {
        self.host.can_prune()
    }

    async fn prune(&self, name: &str) -> clax_git::Result<()> {
        self.host.prune(self.map(name)).await
    }
}

/// A clock stopped at one time: a moved version's commit time.
struct At(chrono::DateTime<chrono::Utc>);

impl clax_core::working::Clock for At {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0
    }
}

fn git_err(e: clax_git::GitError) -> CoreError {
    clax_content_git::core_error(e)
}

/// A file of a version as the files hold it, checked against its row.
struct Checked {
    path: String,
    bytes: Vec<u8>,
    sha256: String,
}

impl Store {
    /// The native content, or an error for a store given its content.
    fn native_or_err(&self) -> Result<&Arc<NativeContent>> {
        self.native_content().ok_or_else(|| {
            CoreError::Io(std::io::Error::other(
                "this store's content is not the home's, so nothing moves",
            ))
        })
    }

    /// The artifacts whose versions are still in files and would move,
    /// oldest first (a fork after its source), deleted ones aside.
    ///
    /// # Errors
    /// Database and repository store errors.
    pub fn content_to_move(&self) -> Result<Vec<ArtifactId>> {
        let native = self.native_or_err()?;
        let rows: Vec<(String, Option<String>)> = self.with_read(|c| {
            let mut st = c.prepare(
                "SELECT id, forked_from_id FROM artifacts WHERE deleted_at IS NULL
                 ORDER BY created_at, id",
            )?;
            Ok(st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })?;
        let mut pending: Vec<(ArtifactId, Option<String>)> = Vec::new();
        for (id, source) in rows {
            let Ok(id) = ArtifactId::parse(&id) else {
                continue;
            };
            // In git with its move unrecorded: a move cut short after its
            // switch, finished by recording it.
            if native.has_files(&id) && (!native.in_git(&id)? || !self.move_recorded(&id)?) {
                pending.push((id, source));
            }
        }
        // A fork after its source, whatever their times say (a fork of a
        // fork after both): each pass takes those whose source is not
        // still waiting.
        let mut out: Vec<ArtifactId> = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let waiting: BTreeSet<String> = pending
                .iter()
                .map(|(id, _)| id.as_str().to_string())
                .collect();
            let before = pending.len();
            let (ready, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(id, source)| {
                source
                    .as_deref()
                    .is_none_or(|s| s == id.as_str() || !waiting.contains(s))
            });
            out.extend(ready.into_iter().map(|(id, _)| id));
            pending = rest;
            if pending.len() == before {
                // A cycle, which forks cannot make: keep the order.
                out.extend(pending.drain(..).map(|(id, _)| id));
            }
        }
        Ok(out)
    }

    /// Moves every artifact still in files into git, one at a time
    /// ([`Store::content_to_move`]), when the home keeps new artifacts in
    /// git; answers each artifact tried with what its move did (none for a
    /// store given its content, which is not the home's). A move that
    /// errs is logged, its error recorded in `content_moves` as a
    /// verification failure is, and answered as failed; the rest go on.
    ///
    /// # Errors
    /// Listing the artifacts.
    pub fn move_all_content(&self) -> Result<Vec<(ArtifactId, Moved)>> {
        let Some(native) = self.native_content() else {
            return Ok(Vec::new());
        };
        if !native.new_in_git() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for id in self.content_to_move()? {
            let moved = match self.move_content(&id) {
                Ok(m) => m,
                Err(e) => {
                    tracing::warn!(artifact = id.as_str(), error = %e, "an artifact's versions did not move into git");
                    let why = e.to_string();
                    self.record_move_failure(&id, &why)?;
                    Moved::Failed(why)
                }
            };
            out.push((id, moved));
        }
        Ok(out)
    }

    /// Moves `id`'s versions from files into git (see the
    /// [module docs](self)).
    ///
    /// # Errors
    /// Database, file and repository store errors: the artifact stays in
    /// files, and moving it again starts over.
    pub fn move_content(&self, id: &ArtifactId) -> Result<Moved> {
        self.move_content_stopping(id, None)
    }

    /// [`Store::move_content`], stopping with an error right after `stop`
    /// as a crash there would (tests).
    ///
    /// # Errors
    /// As [`Store::move_content`]; at `stop`, an error naming it.
    pub fn move_content_stopping(&self, id: &ArtifactId, stop: Option<MoveStep>) -> Result<Moved> {
        self.block_on(self.move_content_async(id, stop))
    }

    async fn move_content_async(&self, id: &ArtifactId, stop: Option<MoveStep>) -> Result<Moved> {
        let native = self.native_or_err()?.clone();
        let _lock = self.lock_content(id).await?;
        let halt = |step: MoveStep| {
            if stop == Some(step) {
                Err(stopped(step))
            } else {
                Ok(())
            }
        };
        if native.in_git(id)? {
            self.finish_move(&native, id, None)?;
            return Ok(Moved::InGit);
        }
        if !native.has_files(id) {
            return Ok(Moved::NotInFiles);
        }
        let host = native.host().clone();
        let staged = staging_name(id);
        host.delete(&staged).await.map_err(git_err)?;
        halt(MoveStep::Cleared)?;
        let staging = Staging {
            host: host.clone(),
            real: repo_name(id.as_str()),
            staged: staged.clone(),
        };
        let forked = self.get_artifact(id)?.and_then(|a| a.forked_from);
        let versions = self.list_versions(id)?;
        // Each present version's files' SHA-256, to verify against.
        let mut expected: BTreeMap<u32, Vec<(String, String)>> = BTreeMap::new();
        for v in &versions {
            let n = v.n;
            if !native
                .home()
                .version_dir(id, n)
                .join(clax_core::publish::INDEX)
                .is_file()
            {
                continue;
            }
            let files = match check_version(&native, id, v).await? {
                Ok(files) => files,
                Err(why) => return self.fail_move(&host, id, &staged, why).await,
            };
            let meta = VersionMeta {
                step: std::fs::read_to_string(
                    native
                        .home()
                        .artifact_dir(id)
                        .join("versions")
                        .join(format!("{n}.step")),
                )
                .ok(),
                ..self.publisher_meta(
                    v.authors.person.as_deref(),
                    v.session_id.as_deref(),
                    v.note.as_deref(),
                )?
            };
            let at = chrono::DateTime::parse_from_rfc3339(&v.created_at)
                .map(|t| t.with_timezone(&chrono::Utc))
                .unwrap_or_else(|_| self.now_utc());
            let git = GitContent::new(
                staging.clone(),
                native.files().clone(),
                committer(),
                Arc::new(At(at)),
            );
            let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            let source_in_git = match &forked {
                Some(f) if n == 1 => ArtifactId::parse(&f.artifact_id)
                    .ok()
                    .filter(|src| native.in_git(src).unwrap_or(false))
                    .map(|src| (src, f.version)),
                _ => None,
            };
            let mut written = false;
            // The source's history only when version 1 holds the source's
            // own bytes: an artifact made with `forked_from` may hold
            // files of its own, and a fork's tree is the source's.
            if let Some((src, src_n)) = source_in_git
                && same_as_source(&native, &src, src_n, &files).await?
            {
                match git.fork(&src, src_n, &paths, id, &meta).await {
                    Ok(_) => written = true,
                    // Its own files are written instead, and verified.
                    Err(e) => tracing::warn!(
                        artifact = id.as_str(),
                        error = %e,
                        "a fork's first version did not move as its source's history"
                    ),
                }
            }
            if !written {
                let meta = match (&forked, n == 1) {
                    (Some(f), true) if meta.note.is_none() => VersionMeta {
                        note: Some(format!(
                            "Forked from {}",
                            clax_git::versions::fork_ref(&f.artifact_id, u64::from(f.version))
                        )),
                        ..meta
                    },
                    _ => meta,
                };
                let write = VersionWrite {
                    carry: Vec::new(),
                    put: files
                        .iter()
                        .map(|f| NewFile {
                            path: &f.path,
                            bytes: &f.bytes,
                            content_type: v
                                .files
                                .get(&f.path)
                                .map(|m| m.content_type.as_str())
                                .unwrap_or(""),
                        })
                        .collect(),
                    meta,
                };
                git.write_version(id, n, &write).await?;
            }
            expected.insert(n, files.into_iter().map(|f| (f.path, f.sha256)).collect());
            halt(MoveStep::Wrote(n))?;
        }
        if let Err(why) = verify(&host, &staged, id, &staging, &native, &expected).await? {
            return self.fail_move(&host, id, &staged, why).await;
        }
        halt(MoveStep::Verified)?;
        host.rename(&staged, &repo_name(id.as_str()))
            .map_err(git_err)?;
        halt(MoveStep::Switched)?;
        self.finish_move(&native, id, Some(expected.len() as u32))?;
        Ok(Moved::Moved(expected.len() as u32))
    }

    /// Records `id`'s move (with `versions`, or the count of its tags when
    /// a resume finishes it) unless it is recorded, and marks its old
    /// `versions/`. Answers whether it recorded anything.
    fn finish_move(
        &self,
        native: &NativeContent,
        id: &ArtifactId,
        versions: Option<u32>,
    ) -> Result<bool> {
        let recorded = self.move_recorded(id)?;
        let versions_dir = native.home().artifact_dir(id).join("versions");
        if recorded {
            return Ok(false);
        }
        let versions = match versions {
            Some(n) => n,
            None => {
                let repo = native
                    .host()
                    .repo(&repo_name(id.as_str()))
                    .map_err(git_err)?;
                match repo {
                    Some(r) => clax_core::content::wait(r.refs())
                        .map_err(git_err)?
                        .keys()
                        .filter(|name| version_of_tag_ref(name).is_some())
                        .count() as u32,
                    None => 0,
                }
            }
        };
        let now = self.now();
        let exists = self.get_artifact_row_exists(id)?;
        if exists {
            self.with_tx(|tx| {
                tx.execute(
                    "INSERT INTO content_moves (artifact_id, tried_at, moved_at, versions, failure)
                     VALUES (?1, ?2, ?2, ?3, NULL)
                     ON CONFLICT (artifact_id) DO UPDATE SET tried_at = ?2, moved_at = ?2,
                         versions = ?3, failure = NULL",
                    params![id.as_str(), now, versions],
                )?;
                Ok(())
            })?;
        }
        if versions_dir.is_dir() {
            let note = format!(
                "These are the files of this artifact's versions as Clax kept them before\n\
                 {now}, when it moved them into git (repos.db in the Clax home). Clax no\n\
                 longer reads or writes them. `clax content cleanup` removes them.\n"
            );
            std::fs::write(versions_dir.join(MOVED_NOTE), note)?;
        }
        Ok(true)
    }

    /// Whether `content_moves` records `id` moved.
    fn move_recorded(&self, id: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM content_moves WHERE artifact_id = ?1 AND moved_at IS NOT NULL)",
                params![id.as_str()],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether the artifacts table has a row for `id`.
    fn get_artifact_row_exists(&self, id: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1)",
                params![id.as_str()],
                |r| r.get(0),
            )?)
        })
    }

    /// Deletes the staging repository of `id` and records `why` its move
    /// failed; the artifact stays in files.
    async fn fail_move(
        &self,
        host: &SqliteHost,
        id: &ArtifactId,
        staged: &str,
        why: String,
    ) -> Result<Moved> {
        host.delete(staged).await.map_err(git_err)?;
        tracing::warn!(artifact = id.as_str(), why = %why, "an artifact's versions stay in files: they did not verify");
        self.record_move_failure(id, &why)?;
        Ok(Moved::Failed(why))
    }

    /// Records `why` the move of `id` failed (it stays in files), unless
    /// its row in `artifacts` is gone. A staging repository left behind is
    /// deleted by the next move.
    fn record_move_failure(&self, id: &ArtifactId, why: &str) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO content_moves (artifact_id, tried_at, moved_at, versions, failure)
                 SELECT ?1, ?2, NULL, NULL, ?3 WHERE EXISTS (SELECT 1 FROM artifacts WHERE id = ?1)
                 ON CONFLICT (artifact_id) DO UPDATE SET tried_at = ?2, moved_at = NULL,
                     versions = NULL, failure = ?3",
                params![id.as_str(), now, why],
            )?;
            Ok(())
        })
    }

    /// Every artifact's move as `content_moves` records it, by artifact,
    /// deleted artifacts aside (their delete clears their row; a row kept
    /// from before is not listed).
    ///
    /// # Errors
    /// Database errors.
    pub fn content_moves(&self) -> Result<Vec<ContentMove>> {
        self.with_read(|c| {
            let mut st = c.prepare(
                "SELECT m.artifact_id, m.tried_at, m.moved_at, m.versions, m.failure
                   FROM content_moves m JOIN artifacts a ON a.id = m.artifact_id
                  WHERE a.deleted_at IS NULL
                  ORDER BY m.artifact_id",
            )?;
            Ok(st
                .query_map([], |r| {
                    Ok(ContentMove {
                        artifact_id: r.get(0)?,
                        tried_at: r.get(1)?,
                        moved_at: r.get(2)?,
                        versions: r.get(3)?,
                        failure: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Removes the old `versions/` directory of each artifact in git once
    /// every file in it that a row records reads back from git with the
    /// same bytes (an artifact with a mismatch keeps its files, and is
    /// answered); with `dry_run`, removes nothing. Answers the directories
    /// removed (or that would be) and the artifacts kept, with why.
    ///
    /// # Errors
    /// Database, file and repository store errors.
    pub fn cleanup_moved_content(&self, dry_run: bool) -> Result<Cleanup> {
        let native = self.native_or_err()?.clone();
        let artifacts = native.home().root().join("artifacts");
        let mut out = Cleanup::default();
        for entry in crate::assets::read_dir_or_empty(&artifacts)? {
            let Some(id) = entry
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| ArtifactId::parse(n).ok())
            else {
                continue;
            };
            let dir = entry.join("versions");
            if !dir.is_dir() || !native.in_git(&id)? {
                continue;
            }
            match self.block_on(same_in_git(self, &native, &id))? {
                Ok(()) => {
                    if !dry_run {
                        std::fs::remove_dir_all(&dir)?;
                    }
                    out.removed.push(dir);
                }
                Err(why) => out.kept.push((id.as_str().to_string(), why)),
            }
        }
        Ok(out)
    }
}

/// What [`Store::cleanup_moved_content`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleanup {
    /// The old `versions/` directories removed (or that would be).
    pub removed: Vec<std::path::PathBuf>,
    /// The artifacts whose old files were kept, with why.
    pub kept: Vec<(String, String)>,
}

/// Each recorded file of each version of `id` present in its old files
/// reads back from git with the same bytes; `Err` naming the first file
/// that does not.
async fn same_in_git(
    store: &Store,
    native: &NativeContent,
    id: &ArtifactId,
) -> Result<std::result::Result<(), String>> {
    for v in store.list_versions(id)? {
        if !native
            .home()
            .version_dir(id, v.n)
            .join(clax_core::publish::INDEX)
            .is_file()
        {
            continue;
        }
        for path in v.files.keys() {
            let old = native.files().read_file(id, v.n, path).await?;
            let new = native.git().read_file(id, v.n, path).await?;
            if old != new {
                return Ok(Err(format!(
                    "version {} {path} differs between its old file and git",
                    v.n
                )));
            }
        }
    }
    Ok(Ok(()))
}

/// Whether each of `files` holds the bytes version `src_n` of `src`, in
/// git, holds at its path.
async fn same_as_source(
    native: &NativeContent,
    src: &ArtifactId,
    src_n: u32,
    files: &[Checked],
) -> Result<bool> {
    for f in files {
        match native.git().read_file(src, src_n, &f.path).await? {
            Some(bytes) if clax_core::audit::sha256_hex(&bytes) == f.sha256 => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// The manifest hash of `files` as builds before
/// [`clax_core::audit::content_manifest_sha256`] left a root `clax.json`
/// out computed it: every file counted.
fn manifest_sha256_counting_every_file(
    files: &BTreeMap<String, clax_core::model::FileMeta>,
) -> Option<String> {
    let mut manifest = Vec::new();
    for (path, meta) in files {
        let sha = meta.sha256.as_deref()?;
        manifest.extend_from_slice(path.as_bytes());
        manifest.push(0);
        manifest.extend_from_slice(sha.as_bytes());
        manifest.push(0);
        manifest.extend_from_slice(meta.size.to_string().as_bytes());
        manifest.push(b'\n');
    }
    Some(format!(
        "sha256:{}",
        clax_core::audit::sha256_hex(&manifest)
    ))
}

/// Version `v` of `id`'s recorded files from the files, each checked
/// against the row (its size and SHA-256), and the row's `content_sha256`
/// against them: the hash of today's manifest, or, for a version written
/// before it left a root `clax.json` out, the hash counting every file;
/// `Err` naming the first mismatch.
async fn check_version(
    native: &NativeContent,
    id: &ArtifactId,
    v: &clax_core::model::Version,
) -> Result<std::result::Result<Vec<Checked>, String>> {
    let n = v.n;
    if let (Some(recorded), Some(computed)) = (
        v.content_sha256.as_deref(),
        clax_core::audit::content_manifest_sha256(&v.files),
    ) && recorded != computed
        && v.files
            .contains_key(clax_core::manifest::MANIFEST_PATH)
            .then(|| manifest_sha256_counting_every_file(&v.files))
            .flatten()
            .as_deref()
            != Some(recorded)
    {
        return Ok(Err(format!(
            "version {n}'s content_sha256 {recorded} is not its files' {computed}"
        )));
    }
    let mut out = Vec::with_capacity(v.files.len());
    for (path, meta) in &v.files {
        let Some(bytes) = native.files().read_file(id, n, path).await? else {
            return Ok(Err(format!("version {n}'s {path} is missing")));
        };
        if bytes.len() as u64 != meta.size {
            return Ok(Err(format!(
                "version {n}'s {path} has {} bytes, its row {}",
                bytes.len(),
                meta.size
            )));
        }
        let sha256 = clax_core::audit::sha256_hex(&bytes);
        if let Some(recorded) = &meta.sha256
            && *recorded != sha256
        {
            return Ok(Err(format!(
                "version {n}'s {path} has SHA-256 {sha256}, its row {recorded}"
            )));
        }
        out.push(Checked {
            path: path.clone(),
            bytes,
            sha256,
        });
    }
    Ok(Ok(out))
}

/// The staging repository `staged` has a version tag for exactly the
/// versions of `expected`, and each of their files reads back with the
/// SHA-256 they name; `Err` naming the first mismatch.
async fn verify(
    host: &SqliteHost,
    staged: &str,
    id: &ArtifactId,
    staging: &Staging,
    native: &NativeContent,
    expected: &BTreeMap<u32, Vec<(String, String)>>,
) -> Result<std::result::Result<(), String>> {
    let tags: BTreeSet<u32> = match host.repo(staged).map_err(git_err)? {
        Some(repo) => repo
            .refs()
            .await
            .map_err(git_err)?
            .keys()
            .filter_map(|name| u32::try_from(version_of_tag_ref(name)?).ok())
            .collect(),
        None => BTreeSet::new(),
    };
    let want: BTreeSet<u32> = expected.keys().copied().collect();
    if tags != want {
        return Ok(Err(format!(
            "the repository holds versions {tags:?}, the files {want:?}"
        )));
    }
    let git = GitContent::new(
        staging.clone(),
        native.files().clone(),
        committer(),
        Arc::new(clax_core::working::SystemClock),
    );
    for (n, files) in expected {
        for (path, sha256) in files {
            let Some(bytes) = git.read_file(id, *n, path).await? else {
                return Ok(Err(format!(
                    "version {n}'s {path} is not in the repository"
                )));
            };
            if clax_core::audit::sha256_hex(&bytes) != *sha256 {
                return Ok(Err(format!(
                    "version {n}'s {path} reads back from the repository with other bytes"
                )));
            }
        }
    }
    Ok(Ok(()))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
#[path = "content_move_tests.rs"]
mod tests;
