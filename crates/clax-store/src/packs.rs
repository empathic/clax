//! The version check every way of making a version passes through
//! ([`clax_core::packs`]).
//!
//! - **Where it runs.** `record_version_locked` (publish, an accepted
//!   candidate, ClaxBot's `draft.publish`, create, restore, drafts, live
//!   snapshots, a job's publish step and pushed commits) and a fork
//!   ([`Store::fork_artifact`]) ask [`Store::check_version_packs`] or
//!   [`Store::check_fork_packs`] under the artifact's content lock, after
//!   the version's files are known and before anything of it is written; a
//!   refusal leaves no content and no row. A thread's move between live
//!   pages (`crate::site`) copies a version's files without this check,
//!   and so refuses to copy one that lists packs
//!   ([`Store::refuse_listed_packs`]).
//! - **What is checked.** Only a version that lists packs
//!   ([`clax_core::packs::listed`]). Whether it does is read from the
//!   `clax.json` the version is sent; when its `clax.json` is carried from
//!   the version below, from that file, read only when the version holds a
//!   path under `packs/` or removes one (a clax that lists a pack holds its
//!   directory, or is refused `missing_pack`; one that removes its last
//!   pack file and keeps the listing is checked, and so refused). So a
//!   version of an artifact with no `packs/` path reads no file for this,
//!   and every version that lists packs is checked, whatever the versions
//!   below it were.
//! - **What is kept.** A version's packs are its files. What the check
//!   worked out of them ([`clax_core::packs::Described`]) is kept as an
//!   asset of the artifact before the version is written
//!   ([`Store::keep_pack_description`]), named by the files it was made
//!   of, so serving a pack reads it ([`Store::pack_description`]) and
//!   checks nothing. It is written again for the same files, and stays
//!   when the version is then not recorded: it says nothing of any
//!   version, only of those files.
//! - **With no check installed** ([`Store::set_version_check`]), a version
//!   that lists packs is refused `packs_unavailable`: a store nobody
//!   configured never records a pack nothing checked.

use super::Store;
use clax_core::content::ContentStore;
use clax_core::manifest::MANIFEST_PATH;
use clax_core::model::FileMeta;
use clax_core::packs::{
    TreeRead, VersionCheck, VersionTree, description_asset, is_pack_path, listed, packs_unavailable,
};
use clax_core::publish::{DecodedFile, FileChange, ValidatedPublish};
use clax_core::{ArtifactId, CoreError, Result};
use std::collections::BTreeMap;
use std::sync::Arc;

impl Store {
    /// Installs `check`, which every version that lists packs passes before
    /// it is written (see the [module docs](self)). Replaces any earlier
    /// one.
    pub fn set_version_check(&self, check: Arc<dyn VersionCheck>) {
        *self.version_check.write().unwrap() = Some(check);
    }

    /// The check installed, when one is.
    fn version_check(&self) -> Option<Arc<dyn VersionCheck>> {
        self.version_check.read().unwrap().clone()
    }

    /// The packs the `clax.json` of version `n` of `id`, whose files are
    /// `files`, lists: read only when it has one and a path under `packs/`.
    ///
    /// # Errors
    /// The content store's.
    pub async fn listed_packs(
        &self,
        id: &ArtifactId,
        n: u32,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<Option<Vec<String>>> {
        if !files.contains_key(MANIFEST_PATH) || !files.keys().any(|p| is_pack_path(p)) {
            return Ok(None);
        }
        let bytes = self
            .content
            .read_file(id, n, MANIFEST_PATH)
            .await?
            .ok_or_else(|| clax_core::content::missing(id, n, MANIFEST_PATH))?;
        Ok(listed(&bytes))
    }

    /// Checks version `expected + 1` of `id`, made from `p` over version
    /// `expected`'s files `prev`, `carried` of them carried unchanged:
    /// nothing to check when it lists no pack; else the installed check,
    /// given every file of the version (`carried` read from version
    /// `expected`, the rest from `p`). Under `id`'s content lock, before
    /// anything of the version is written.
    ///
    /// # Errors
    /// `packs_unavailable` when it lists packs and no check is installed;
    /// the check's refusal ([`CoreError::PackRefused`]); the content
    /// store's.
    pub(super) async fn check_version_packs(
        &self,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        carried: &[&String],
        prev: &BTreeMap<String, FileMeta>,
    ) -> Result<()> {
        // A version that holds a path under `packs/`, or removes one, may
        // list packs: a carried `clax.json` is read for it.
        let any_pack_path = carried.iter().any(|c| is_pack_path(c))
            || p.files.keys().any(|path| is_pack_path(path));
        let packs = match p.files.get(MANIFEST_PATH) {
            Some(FileChange::Put(f)) => listed(&f.bytes),
            Some(FileChange::Remove) => None,
            None if any_pack_path && carried.iter().any(|c| *c == MANIFEST_PATH) => {
                let bytes = self
                    .content
                    .read_file(id, expected, MANIFEST_PATH)
                    .await?
                    .ok_or_else(|| clax_core::content::missing(id, expected, MANIFEST_PATH))?;
                listed(&bytes)
            }
            None => None,
        };
        let Some(packs) = packs else {
            return Ok(());
        };
        let check = self.version_check().ok_or_else(packs_unavailable)?;
        let mut files: BTreeMap<String, FileMeta> = carried
            .iter()
            .map(|path| ((*path).clone(), prev[*path].clone()))
            .collect();
        for (path, change) in &p.files {
            if let FileChange::Put(f) = change {
                files.insert(
                    path.clone(),
                    FileMeta {
                        content_type: f.content_type.clone(),
                        size: f.bytes.len() as u64,
                        sha256: Some(clax_core::audit::sha256_hex(&f.bytes)),
                    },
                );
            }
        }
        let reader = Sent {
            content: &*self.content,
            id,
            below: expected,
            p,
        };
        let described = check
            .check(&VersionTree::new(id, expected + 1, &packs, &files, &reader))
            .await?;
        if let Some(d) = described {
            self.keep_pack_description(id, &d.key, &d.bytes).await?;
        }
        Ok(())
    }

    /// The description kept for the pack files `key` names, of artifact
    /// `id`; `None` when none is kept.
    ///
    /// # Errors
    /// The content store's.
    pub async fn pack_description(&self, id: &ArtifactId, key: &str) -> Result<Option<Vec<u8>>> {
        self.content.read_asset(&description_asset(id, key)).await
    }

    /// Keeps `bytes` as the description of the pack files `key` names, of
    /// artifact `id`, replacing any kept for them.
    ///
    /// # Errors
    /// The content store's.
    pub async fn keep_pack_description(
        &self,
        id: &ArtifactId,
        key: &str,
        bytes: &[u8],
    ) -> Result<()> {
        self.content
            .put_asset(&description_asset(id, key), bytes)
            .await
    }

    /// Checks a fork `to` of version `n` of `from`, as its version 1:
    /// nothing to check when the source lists no pack; else the installed
    /// check over the source's files `files`, read from `from`'s version
    /// `n` (the tree names the fork and its version 1).
    ///
    /// # Errors
    /// As [`Store::check_version_packs`].
    pub(super) async fn check_fork_packs(
        &self,
        from: &ArtifactId,
        n: u32,
        to: &ArtifactId,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<()> {
        let Some(packs) = self.listed_packs(from, n, files).await? else {
            return Ok(());
        };
        let check = self.version_check().ok_or_else(packs_unavailable)?;
        let reader = Kept {
            content: &*self.content,
            id: from,
            n,
        };
        let described = check
            .check(&VersionTree::new(to, 1, &packs, files, &reader))
            .await?;
        if let Some(d) = described {
            self.keep_pack_description(to, &d.key, &d.bytes).await?;
        }
        Ok(())
    }

    /// Refuses a copy of version `n` of `id`, whose files are `files`, that
    /// lists packs: a copy that passes no version check (a thread's move
    /// between live pages, `crate::site`) may not carry packs nothing
    /// checked for it.
    ///
    /// # Errors
    /// `invalid_argument` when it lists packs; the content store's.
    pub(super) async fn refuse_listed_packs(
        &self,
        id: &ArtifactId,
        n: u32,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<()> {
        if self.listed_packs(id, n, files).await?.is_some() {
            return Err(CoreError::invalid(
                "invalid_argument",
                format!(
                    "version {n} of {id} lists packs in its clax.json, and a copy of it would carry them unchecked"
                ),
            ));
        }
        Ok(())
    }

    /// `p`, a draft's first version of the app `of`, with the `packs/`
    /// files of `of`'s current version that `p` does not name, when the
    /// `clax.json` `p` writes lists packs: the draft holds the packs it
    /// lists, as the app's next version from `p` would.
    ///
    /// # Errors
    /// The content store's and the database's.
    pub(super) async fn with_apps_packs(
        &self,
        of: &ArtifactId,
        mut p: ValidatedPublish,
    ) -> Result<ValidatedPublish> {
        let lists = matches!(p.files.get(MANIFEST_PATH),
            Some(FileChange::Put(f)) if listed(&f.bytes).is_some());
        if !lists {
            return Ok(p);
        }
        let Some(app) = self.get_artifact(of)? else {
            return Ok(p);
        };
        let Some(current) = self.get_version(of, app.current_version)? else {
            return Ok(p);
        };
        for (path, meta) in &current.files {
            if !is_pack_path(path) || p.files.contains_key(path) {
                continue;
            }
            let bytes = self
                .content
                .read_file(of, current.n, path)
                .await?
                .ok_or_else(|| clax_core::content::missing(of, current.n, path))?;
            p.files.insert(
                path.clone(),
                FileChange::Put(DecodedFile {
                    bytes,
                    content_type: meta.content_type.clone(),
                }),
            );
        }
        Ok(p)
    }
}

/// The files of a version about to be written: those `p` puts, and the rest
/// as version `below` of `id` holds them.
struct Sent<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    below: u32,
    p: &'a ValidatedPublish,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for Sent<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match self.p.files.get(path) {
            Some(FileChange::Put(f)) => Ok(Some(f.bytes.clone())),
            Some(FileChange::Remove) => Ok(None),
            None => self.content.read_file(self.id, self.below, path).await,
        }
    }
}

/// The files of version `n` of `id`, as it holds them.
struct Kept<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    n: u32,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for Kept<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.content.read_file(self.id, self.n, path).await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
pub(crate) mod fake;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
