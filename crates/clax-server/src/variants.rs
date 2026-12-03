//! The check every document write of an artifact passes for the packs'
//! variants (Pack API reference 6.4, 11.1): a write to `clax:agents`, from
//! any writer and through any write path, is a variant
//! (`clax_pack::variant::check_write`) or is refused `invalid_argument`
//! with a message that starts with the refusal's code; a collection below
//! `clax:agents` is refused `invalid_path`. Every other collection costs
//! one comparison of strings.
//!
//! A daemon installs it on its store (`crate::packs::install`), which
//! gives it to each artifact store it opens; the hosted Worker gives it to
//! each artifact's Durable Object store itself.

use clax_core::db::DocCheck;
use std::sync::Arc;

/// The check, under the reference's default limits
/// (`clax_pack::Settings::default`, a variant's words at most 4 KiB).
#[must_use]
pub fn check() -> Arc<dyn DocCheck> {
    Arc::new(clax_pack::variant::WriteCheck::default())
}
