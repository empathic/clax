//! Branches kept beside a store's assets ([Branches](super#branches)):
//! the default of [`ContentStore::write_branch`],
//! [`ContentStore::read_branch_file`] and [`ContentStore::drop_branch`] for
//! every store.
//!
//! A branch `<b>` of artifact `<id>` is the asset `candidate-<b>.json`
//! (its record: the version it is off, the paths it carries from it, and
//! for each file it puts the asset holding its bytes) and one asset
//! `candidate-<b>-<i>.bin` per put file. No asset row names them, so no
//! asset route serves them (every read goes through a row), and they are
//! never in a version's history: in git they are not objects of the
//! artifact's repository, so a git client can neither list, fetch nor write
//! them. A carried path is read from the version the branch is off, which
//! is immutable. The record is written last and dropped first, so a branch
//! is there exactly while its record is.

use super::{AssetKey, ContentStore, VersionWrite, bad_branch, is_branch_name, present};
use crate::{ArtifactId, Result};
use serde::{Deserialize, Serialize};

/// A branch's record: the asset `candidate-<b>.json`.
#[derive(Serialize, Deserialize)]
struct Record {
    base: u32,
    carry: Vec<String>,
    /// Each put file's path, its bytes in the asset `candidate-<b>-<i>`
    /// for its index `i` here.
    put: Vec<String>,
}

fn record_key(id: &ArtifactId, branch: &str) -> AssetKey {
    AssetKey {
        artifact: id.clone(),
        id: format!("candidate-{branch}"),
        ext: "json".into(),
    }
}

fn file_key(id: &ArtifactId, branch: &str, i: usize) -> AssetKey {
    AssetKey {
        artifact: id.clone(),
        id: format!("candidate-{branch}-{i}"),
        ext: "bin".into(),
    }
}

async fn record<S: ContentStore + ?Sized>(
    store: &S,
    id: &ArtifactId,
    branch: &str,
) -> Result<Option<Record>> {
    if !is_branch_name(branch) {
        return Ok(None);
    }
    let Some(bytes) = store.read_asset(&record_key(id, branch)).await? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| crate::CoreError::Corrupt {
            artifact_id: id.to_string(),
            column: "branch record",
            version: None,
        })
}

/// [`ContentStore::write_branch`] beside `store`'s assets.
///
/// # Errors
/// `invalid_path` for a bad name or path; `present` when the branch is
/// there; the store's.
pub async fn write<S: ContentStore + ?Sized>(
    store: &S,
    id: &ArtifactId,
    branch: &str,
    base: u32,
    write: &VersionWrite<'_>,
) -> Result<()> {
    if !is_branch_name(branch) {
        return Err(bad_branch(branch));
    }
    for path in write
        .carry
        .iter()
        .copied()
        .chain(write.put.iter().map(|f| f.path))
    {
        crate::publish::check_path(path)?;
    }
    if store.read_asset(&record_key(id, branch)).await?.is_some() {
        return Err(present(id, base));
    }
    for (i, f) in write.put.iter().enumerate() {
        store.put_asset(&file_key(id, branch, i), f.bytes).await?;
    }
    let rec = Record {
        base,
        carry: write.carry.iter().map(|p| (*p).to_string()).collect(),
        put: write.put.iter().map(|f| f.path.to_string()).collect(),
    };
    store
        .put_asset(
            &record_key(id, branch),
            &serde_json::to_vec(&rec).expect("serialisable record"),
        )
        .await
}

/// [`ContentStore::read_branch_file`] beside `store`'s assets.
///
/// # Errors
/// The store's.
pub async fn read_file<S: ContentStore + ?Sized>(
    store: &S,
    id: &ArtifactId,
    branch: &str,
    path: &str,
) -> Result<Option<Vec<u8>>> {
    let Some(rec) = record(store, id, branch).await? else {
        return Ok(None);
    };
    if let Some(i) = rec.put.iter().position(|p| p == path) {
        return store.read_asset(&file_key(id, branch, i)).await;
    }
    if rec.carry.iter().any(|p| p == path) {
        return store.read_file(id, rec.base, path).await;
    }
    Ok(None)
}

/// [`ContentStore::drop_branch`] beside `store`'s assets: its record
/// first, then its files.
///
/// # Errors
/// The store's.
pub async fn drop<S: ContentStore + ?Sized>(
    store: &S,
    id: &ArtifactId,
    branch: &str,
) -> Result<()> {
    let Some(rec) = record(store, id, branch).await? else {
        return Ok(());
    };
    store.delete_asset(&record_key(id, branch)).await?;
    for i in 0..rec.put.len() {
        store.delete_asset(&file_key(id, branch, i)).await?;
    }
    Ok(())
}
