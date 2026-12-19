//! Transitional (remove once every visitor cookie minted before per-clax
//! keys has expired: `VISITOR_MAX_AGE_S`, a year, after the deploy that
//! gave each clax its own keys). A clax's own store keeps which visitor ID
//! a visitor cookie minted under the instance's own keys stands for, as
//! the Worker named it, by the cookie's secret's SHA-256 (migration 81's
//! `clax_visitor_bridge`): that visitor keeps their ID on the clax's site,
//! also while the Worker cannot check their cookie.

use super::Store;
use clax_core::Result;
use rusqlite::{OptionalExtension, params};

impl Store {
    /// The visitor ID kept for the visitor cookie whose secret's SHA-256 is
    /// `secret_sha256`, if one is.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_visitor_of(&self, secret_sha256: &str) -> Result<Option<String>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT visitor_id FROM clax_visitor_bridge WHERE secret_sha256 = ?1",
                params![secret_sha256],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Keeps `visitor_id` as the visitor ID of the visitor cookie whose
    /// secret's SHA-256 is `secret_sha256`; a second keep replaces it.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_visitor_keep(&self, secret_sha256: &str, visitor_id: &str) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO clax_visitor_bridge (secret_sha256, visitor_id, made_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (secret_sha256) DO UPDATE SET visitor_id = excluded.visitor_id",
                params![secret_sha256, visitor_id, now],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use crate::test_util::store;

    #[test]
    fn a_visitor_kept_is_read_back_by_its_secrets_hash_alone() {
        let (_d, st) = store();
        assert_eq!(st.clax_visitor_of("aa").unwrap(), None);
        st.clax_visitor_keep("aa", "v_0123456789abcdef012345")
            .unwrap();
        assert_eq!(
            st.clax_visitor_of("aa").unwrap().as_deref(),
            Some("v_0123456789abcdef012345")
        );
        assert_eq!(st.clax_visitor_of("bb").unwrap(), None);
    }
}
