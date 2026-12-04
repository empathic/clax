//! [`NativeContent`]: the content store a native home opens
//! ([`crate::Store::open_with`]). Versions are kept in git, as on the
//! hosted Worker: `clax_content_git::GitContent` over the home's
//! `repos.db` ([`crate::repos::SqliteHost`]), one repository `a-<id>` per
//! artifact. An artifact a build before git kept in files
//! (`artifacts/<id>/versions/`, [`FsContent`]) stays there, read and
//! written as before, until the daemon moves it ([`crate::content_move`]).
//!
//! Per artifact, its versions are:
//!
//! - in git when `repos.db` holds its repository `a-<id>`;
//! - else in files when `artifacts/<id>/versions/` exists;
//! - else (a new artifact) where the home keeps new artifacts: git, or
//!   files when `[content] store = "files"`
//!   (`clax_core::config::HomeConfig::content_in_git`).
//!
//! An artifact is never in both: the move makes its repository under
//! another name and renames it to `a-<id>` in one transaction once every
//! version is verified, and from then on its `versions/` directory is only
//! the old copy, which `clax content cleanup` removes.
//!
//! A proposed version's branch ([`ContentStore::write_branch`]) is kept
//! beside the home's assets whatever the store of versions
//! (`clax_core::content::branch`), never in git, so a move leaves it
//! where it is.
//!
//! Assets, clips and blobs are files under the home whatever the store of
//! versions, as on the Worker, where assets are never in git
//! (`clax_content_git::AssetStore`). [`ContentStore::local_file`] of a file
//! kept in git checks it out once into `checkouts/<id>/<n>/<path>` under
//! the home (written whole, then renamed into place), so a local agent
//! still gets a file to open; a removed version and a deleted artifact take
//! their checkouts with them, and the directory can be removed at any time.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use clax_content_git::GitContent;
use clax_core::content::fs::FsContent;
use clax_core::content::{
    AssetKey, ContentStore, NewFile, PushedCommit, PushedFile, Pusher, RepoToken, VersionMeta,
    VersionWrite, missing,
};
use clax_core::working::Clock;
use clax_core::{ArtifactId, Home, Result};
use clax_git::versions::{fork_ref, repo_name};
use clax_git::{Person, RepoHost};

use crate::repos::{SqliteHost, repos_path};

/// Who commits what no person published (a fork's version 1, a version
/// whose publisher the store does not know), as on the Worker.
pub fn committer() -> Person {
    Person {
        name: "Clax".into(),
        email: "clax@users.clax.dev".into(),
    }
}

/// The name a move makes an artifact's repository under before it is
/// verified and renamed to `a-<id>` ([`crate::content_move`]).
pub fn staging_name(id: &ArtifactId) -> String {
    format!("m-{}", id.as_str())
}

/// `checkouts/<id>` under the home: the files of `id` kept in git that
/// [`ContentStore::local_file`] checked out.
pub fn checkouts_dir(home: &Home, id: &ArtifactId) -> PathBuf {
    home.root().join("checkouts").join(id.as_str())
}

/// Versions kept in git, in `repos.db`.
pub type NativeGit = GitContent<SqliteHost, FsContent>;

/// Where an artifact's versions are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In `repos.db`, as `a-<id>`.
    Git,
    /// In `artifacts/<id>/versions/`.
    Files,
}

/// The native home's content. See the [module docs](self).
pub struct NativeContent {
    home: Home,
    files: FsContent,
    git: NativeGit,
    /// Where a new artifact's versions go.
    new_in_git: bool,
}

impl std::fmt::Debug for NativeContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeContent")
            .field("home", &self.home)
            .field("new_in_git", &self.new_in_git)
            .finish_non_exhaustive()
    }
}

impl NativeContent {
    /// The content of `home`: its `repos.db` (made when missing) and its
    /// files, committing at `clock`'s time; a new artifact's versions in
    /// git when `new_in_git`, else in files.
    ///
    /// # Errors
    /// As [`SqliteHost::open`]: a `repos.db` a later clax wrote is refused.
    pub fn open(home: &Home, clock: Arc<dyn Clock>, new_in_git: bool) -> Result<NativeContent> {
        let host = SqliteHost::open(&repos_path(home))?;
        let files = FsContent::with_clock(home.clone(), clock.clone());
        Ok(NativeContent {
            home: home.clone(),
            git: GitContent::new(host, files.clone(), committer(), clock),
            files,
            new_in_git,
        })
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    /// The repositories.
    pub fn host(&self) -> &SqliteHost {
        self.git.host()
    }

    /// The home's files: assets, clips, blobs, and the versions of
    /// artifacts not in git.
    pub fn files(&self) -> &FsContent {
        &self.files
    }

    /// The versions kept in git.
    pub fn git(&self) -> &NativeGit {
        &self.git
    }

    /// Whether a new artifact's versions go to git.
    pub fn new_in_git(&self) -> bool {
        self.new_in_git
    }

    /// Whether `id`'s versions are in git: `repos.db` holds `a-<id>`.
    ///
    /// # Errors
    /// The repository store's.
    pub fn in_git(&self, id: &ArtifactId) -> Result<bool> {
        self.host()
            .exists(&repo_name(id.as_str()))
            .map_err(clax_content_git::core_error)
    }

    /// Whether `id` has versions in files: `artifacts/<id>/versions/`.
    pub fn has_files(&self, id: &ArtifactId) -> bool {
        self.home.artifact_dir(id).join("versions").is_dir()
    }

    /// Where `id`'s versions are (see the [module docs](self)).
    ///
    /// # Errors
    /// The repository store's.
    pub fn place(&self, id: &ArtifactId) -> Result<Place> {
        if self.in_git(id)? {
            Ok(Place::Git)
        } else if self.has_files(id) || !self.new_in_git {
            Ok(Place::Files)
        } else {
            Ok(Place::Git)
        }
    }

    fn store(&self, place: Place) -> &dyn ContentStore {
        match place {
            Place::Git => &self.git,
            Place::Files => &self.files,
        }
    }

    fn of(&self, id: &ArtifactId) -> Result<&dyn ContentStore> {
        Ok(self.store(self.place(id)?))
    }

    /// Removes what [`ContentStore::local_file`] checked out of version `n`
    /// of `id` (all of `id`'s with `None`).
    fn drop_checkouts(&self, id: &ArtifactId, n: Option<u32>) -> Result<()> {
        let mut dir = checkouts_dir(&self.home, id);
        if let Some(n) = n {
            dir = dir.join(n.to_string());
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// The checked-out copy of `path` in version `n` of `id`, kept in git:
    /// written whole and renamed into place the first time it is asked
    /// for; `None` when the version or file is not there.
    fn checkout(&self, id: &ArtifactId, n: u32, path: &str) -> Option<PathBuf> {
        clax_core::publish::check_path(path).ok()?;
        let target = checkouts_dir(&self.home, id).join(n.to_string()).join(path);
        if target.is_file() {
            return Some(target);
        }
        let bytes = clax_core::content::wait(self.git.read_file(id, n, path)).ok()??;
        std::fs::create_dir_all(target.parent()?).ok()?;
        let mut tmp = target.clone().into_os_string();
        tmp.push(format!(".{}.tmp", clax_core::new_ulid()));
        let tmp = PathBuf::from(tmp);
        if std::fs::write(&tmp, &bytes)
            .and_then(|()| std::fs::rename(&tmp, &target))
            .is_err()
        {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        Some(target)
    }

    /// Reads `paths` of version `from_n` of `from`, wherever it is kept.
    async fn read_all(
        &self,
        from: &ArtifactId,
        from_n: u32,
        paths: &[&str],
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let source = self.of(from)?;
        let mut read = Vec::with_capacity(paths.len());
        for path in paths {
            let bytes = source
                .read_file(from, from_n, path)
                .await?
                .ok_or_else(|| missing(from, from_n, path))?;
            read.push(((*path).to_string(), bytes));
        }
        Ok(read)
    }
}

/// A version of `read`'s files, published as `meta` says.
fn write_of(read: &[(String, Vec<u8>)], meta: VersionMeta) -> VersionWrite<'_> {
    VersionWrite {
        carry: Vec::new(),
        put: read
            .iter()
            .map(|(path, bytes)| NewFile {
                path,
                bytes,
                content_type: "",
            })
            .collect(),
        meta,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ContentStore for NativeContent {
    async fn read_file(&self, id: &ArtifactId, n: u32, path: &str) -> Result<Option<Vec<u8>>> {
        self.of(id)?.read_file(id, n, path).await
    }

    async fn write_version(&self, id: &ArtifactId, n: u32, write: &VersionWrite<'_>) -> Result<()> {
        self.of(id)?.write_version(id, n, write).await
    }

    /// Within the files, the files' own copy; otherwise each file read
    /// where `from` is kept and written where `to` is.
    async fn copy_version(
        &self,
        from: &ArtifactId,
        from_n: u32,
        paths: &[&str],
        to: &ArtifactId,
        to_n: u32,
    ) -> Result<()> {
        let target = self.place(to)?;
        if target == Place::Files && self.place(from)? == Place::Files {
            return self.files.copy_version(from, from_n, paths, to, to_n).await;
        }
        let read = self.read_all(from, from_n, paths).await?;
        self.store(target)
            .write_version(to, to_n, &write_of(&read, VersionMeta::default()))
            .await
    }

    /// From git into git, git's fork (the source's history up to the
    /// forked version); from files into files, the files' copy. From one
    /// to the other, version 1 holds the files with the note `Forked from
    /// <artifact ID>@v<n>`, without the source's history.
    async fn fork(
        &self,
        from: &ArtifactId,
        from_n: u32,
        paths: &[&str],
        to: &ArtifactId,
        meta: &VersionMeta,
    ) -> Result<()> {
        let target = self.place(to)?;
        match (self.place(from)?, target) {
            (Place::Git, Place::Git) => self.git.fork(from, from_n, paths, to, meta).await,
            (Place::Files, Place::Files) => self.files.fork(from, from_n, paths, to, meta).await,
            _ => {
                let read = self.read_all(from, from_n, paths).await?;
                let meta = VersionMeta {
                    note: Some(format!(
                        "Forked from {}",
                        fork_ref(from.as_str(), u64::from(from_n))
                    )),
                    ..meta.clone()
                };
                self.store(target)
                    .write_version(to, 1, &write_of(&read, meta))
                    .await
            }
        }
    }

    async fn remove_version(&self, id: &ArtifactId, n: u32) -> Result<()> {
        self.of(id)?.remove_version(id, n).await?;
        self.drop_checkouts(id, Some(n))
    }

    async fn unrecorded_step(&self, id: &ArtifactId, n: u32) -> Result<Option<String>> {
        self.of(id)?.unrecorded_step(id, n).await
    }

    /// Its repository, a staging repository a move left, its files and its
    /// checkouts.
    async fn delete_artifact(&self, id: &ArtifactId) -> Result<()> {
        let host = self.host();
        for name in [repo_name(id.as_str()), staging_name(id)] {
            host.delete(&name)
                .await
                .map_err(clax_content_git::core_error)?;
        }
        self.files.delete_artifact(id).await?;
        self.drop_checkouts(id, None)
    }

    async fn put_asset(&self, key: &AssetKey, bytes: &[u8]) -> Result<()> {
        self.files.put_asset(key, bytes).await
    }

    async fn read_asset(&self, key: &AssetKey) -> Result<Option<Vec<u8>>> {
        self.files.read_asset(key).await
    }

    async fn delete_asset(&self, key: &AssetKey) -> Result<()> {
        self.files.delete_asset(key).await
    }

    async fn put_clip(&self, id: &ArtifactId, thread: &str, bytes: &[u8]) -> Result<()> {
        self.files.put_clip(id, thread, bytes).await
    }

    async fn read_clip(&self, id: &ArtifactId, thread: &str) -> Result<Option<Vec<u8>>> {
        self.files.read_clip(id, thread).await
    }

    async fn delete_clip(&self, id: &ArtifactId, thread: &str) -> Result<()> {
        self.files.delete_clip(id, thread).await
    }

    async fn pushed_commits(&self, id: &ArtifactId, after: u32) -> Result<Vec<PushedCommit>> {
        self.of(id)?.pushed_commits(id, after).await
    }

    async fn pushed_files(
        &self,
        id: &ArtifactId,
        commit: &str,
        base: u32,
        published: &BTreeMap<String, clax_core::model::FileMeta>,
    ) -> Result<Vec<PushedFile>> {
        self.of(id)?.pushed_files(id, commit, base, published).await
    }

    async fn tag_pushed(&self, id: &ArtifactId, n: u32, commit: &str) -> Result<bool> {
        self.of(id)?.tag_pushed(id, n, commit).await
    }

    async fn untag_pushed(&self, id: &ArtifactId, n: u32, commit: &str) -> Result<()> {
        self.of(id)?.untag_pushed(id, n, commit).await
    }

    async fn pushers(&self, id: &ArtifactId, commits: &[String]) -> Result<Vec<Option<Pusher>>> {
        self.of(id)?.pushers(id, commits).await
    }

    async fn repo_tokens(&self, id: &ArtifactId) -> Result<Vec<RepoToken>> {
        self.of(id)?.repo_tokens(id).await
    }

    async fn revoke_repo_token(&self, id: &ArtifactId, token: &str) -> Result<()> {
        self.of(id)?.revoke_repo_token(id, token).await
    }

    /// The files' path for an artifact in files; for one in git, its
    /// checked-out copy.
    fn local_file(&self, id: &ArtifactId, n: u32, path: &str) -> Option<PathBuf> {
        match self.place(id).ok()? {
            Place::Files => self.files.local_file(id, n, path),
            Place::Git => self.checkout(id, n, path),
        }
    }

    fn local_clip(&self, id: &ArtifactId, thread: &str) -> Option<PathBuf> {
        self.files.local_clip(id, thread)
    }

    fn keeps_blobs(&self) -> bool {
        true
    }

    async fn put_blob(&self, sha256: &str, bytes: &[u8]) -> Result<()> {
        self.files.put_blob(sha256, bytes).await
    }

    async fn read_blob(&self, sha256: &str) -> Result<Option<Vec<u8>>> {
        self.files.read_blob(sha256).await
    }

    async fn delete_blob(&self, sha256: &str) -> Result<()> {
        self.files.delete_blob(sha256).await
    }

    async fn blob_names(&self) -> Result<Vec<String>> {
        self.files.blob_names().await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::content::wait;
    use clax_core::working::ManualClock;

    fn content(new_in_git: bool) -> (tempfile::TempDir, NativeContent) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        home.ensure_dirs().unwrap();
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let c = NativeContent::open(&home, clock, new_in_git).unwrap();
        (dir, c)
    }

    fn one(bytes: &[u8]) -> VersionWrite<'_> {
        VersionWrite {
            carry: Vec::new(),
            put: vec![NewFile {
                path: "index.html",
                bytes,
                content_type: "text/html",
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_contract_holds_with_new_artifacts_in_git() {
        let (_d, c) = content(true);
        wait(clax_core::content::contract::run(&c));
        assert!(
            !c.home()
                .root()
                .join("artifacts")
                .read_dir()
                .unwrap()
                .any(|e| { e.unwrap().path().join("versions").exists() }),
            "no version is kept in files"
        );
    }

    #[test]
    fn the_contract_holds_with_new_artifacts_in_files() {
        let (_d, c) = content(false);
        wait(clax_core::content::contract::run(&c));
        assert!(c.host().names().unwrap().is_empty(), "no repository");
    }

    #[test]
    fn an_artifact_stays_where_its_versions_are_whatever_the_setting() {
        let (dir, c) = content(false);
        let old = ArtifactId::generate();
        wait(c.write_version(&old, 1, &one(b"<p>files"))).unwrap();
        assert_eq!(c.place(&old).unwrap(), Place::Files);
        drop(c);
        let home = Home::at(dir.path().join("ax"));
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let c = NativeContent::open(&home, clock, true).unwrap();
        let new = ArtifactId::generate();
        wait(c.write_version(&new, 1, &one(b"<p>git"))).unwrap();
        assert_eq!(c.place(&old).unwrap(), Place::Files);
        assert_eq!(c.place(&new).unwrap(), Place::Git);
        wait(c.write_version(&old, 2, &one(b"<p>files 2"))).unwrap();
        assert!(home.version_dir(&old, 2).join("index.html").is_file());
        assert!(!c.has_files(&new));
        // A fork across the two holds the files, its note naming the source.
        let fork = ArtifactId::generate();
        wait(c.fork(&old, 2, &["index.html"], &fork, &VersionMeta::default())).unwrap();
        assert_eq!(c.place(&fork).unwrap(), Place::Git);
        assert_eq!(
            wait(c.read_file(&fork, 1, "index.html")).unwrap().unwrap(),
            b"<p>files 2"
        );
        // A copy from git into files.
        let back = ArtifactId::generate();
        std::fs::create_dir_all(home.artifact_dir(&back).join("versions")).unwrap();
        wait(c.copy_version(&new, 1, &["index.html"], &back, 1)).unwrap();
        assert!(home.version_dir(&back, 1).join("index.html").is_file());
    }

    #[test]
    fn a_file_in_git_is_checked_out_for_a_local_agent_and_goes_with_its_version() {
        let (_d, c) = content(true);
        let id = ArtifactId::generate();
        wait(c.write_version(&id, 1, &one(b"<p>1"))).unwrap();
        let path = c.local_file(&id, 1, "index.html").expect("checked out");
        assert!(path.starts_with(checkouts_dir(c.home(), &id)));
        assert_eq!(std::fs::read(&path).unwrap(), b"<p>1");
        assert_eq!(c.local_file(&id, 1, "gone.css"), None);
        assert_eq!(c.local_file(&id, 1, "../index.html"), None);
        assert_eq!(c.local_file(&id, 2, "index.html"), None);
        // Version 1 is removed and written again with other bytes: its
        // checkout goes with it.
        wait(c.remove_version(&id, 1)).unwrap();
        assert!(!path.exists());
        wait(c.write_version(&id, 1, &one(b"<p>again"))).unwrap();
        let again = c.local_file(&id, 1, "index.html").unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), b"<p>again");
        wait(c.delete_artifact(&id)).unwrap();
        assert!(!checkouts_dir(c.home(), &id).exists());
        assert!(!c.in_git(&id).unwrap());
    }
}
