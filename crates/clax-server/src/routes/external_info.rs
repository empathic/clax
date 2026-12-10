//! External context visibility (`artifacts.external_info`): controls whether
//! sanitized git turn metadata (repo, branch, commit links) and bounded
//! Toolpath turn snippets are exposed on an artifact's threads.
//!
//! Defaults to visible on a local daemon and hidden on a hosted Clax
//! (`external_info = 'default'`). Administrators toggle it via
//! `PATCH /api/artifacts/<aid> {"external_info": true | false}`.

use clax_core::ArtifactId;
use clax_store::Store;

/// Whether external context is visible for artifact `id` under the current
/// deployment mode (`hosted`).
///
/// # Errors
/// The store's.
pub fn is_visible(st: &Store, id: &ArtifactId, hosted: bool) -> clax_core::Result<bool> {
    Ok(st.external_info(id)?.is_visible(hosted))
}
