//! The grant graph, as the store keeps it: every permission a recorded
//! edge from a granter to a grantee ([`clax_core::grants`] has the rule
//! that reads them).
//!
//! - A **grant** is a row of `access_grants`: who gave it, to whom, the
//!   access it carries ([`Caps`], as [`Caps::to_json`]), the grant it is
//!   derived from when it has one, the event that issued it, and when it
//!   expires or ended. It is **live** while it has not ended and is not
//!   past its expiry.
//! - A **party** is named by a string: the install itself
//!   ([`clax_core::grants::INSTANCE`]), the owner ([`OWNER`]), and each
//!   holder by its kind and what proves it ([`browser_holder`]).
//! - Nothing holds anything but through these rows: a holder no live
//!   grant reaches holds nothing ([`Store::holder_caps`]).
//! - Every grant issued is journaled `grant.issue` (`grant_id`, `granter`,
//!   `grantee`, `access`, `event`, and `expires_at` when it has one) and
//!   every one ended `grant.revoke` (`grant_id`, and `by`: why it ended),
//!   in the transaction that changes it.
//!
//! On a local daemon the grants so far are the install's to the owner
//! ([`Store::ensure_root_grant_in`]) and the owner's to each browser that
//! signed in ([`crate::browser_login`]). A hosted daemon writes none yet.

use super::Store;
use clax_core::Result;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::grants::{Caps, Grant, INSTANCE};
use rusqlite::{Transaction, params};

/// The owner, as a party of the grant graph.
pub const OWNER: &str = "owner";

/// The event of the install's grant to the owner.
pub const EVENT_INSTALL: &str = "install";
/// The event of a grant issued at a sign-in.
pub const EVENT_SIGNIN: &str = "signin";
/// The event of a grant issued for what an earlier build implied.
pub const EVENT_MIGRATION: &str = "migration";

/// Why a grant ended: its holder did (a sign-out, `clax logout`).
pub const END_HOLDER_ENDED: &str = "holder_ended";
/// Why a grant ended: whoever may revoke it did.
pub const END_REVOKED: &str = "revoked";

/// The holder an owner browser session is: `browser:` and its cookie's
/// SHA-256.
pub fn browser_holder(sha256: &str) -> String {
    format!("browser:{sha256}")
}

impl Store {
    /// Issues a grant in `tx`: its ID.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn issue_grant_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        granter: &str,
        grantee: &str,
        access: &Caps,
        event: &str,
        expires_at: Option<&str>,
    ) -> Result<String> {
        let id = format!("acg_{}", clax_core::new_ulid());
        tx.execute(
            "INSERT INTO access_grants (id, granter, grantee, access_json, event, issued_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                granter,
                grantee,
                access.to_json().to_string(),
                event,
                self.now(),
                expires_at
            ],
        )?;
        let mut rec = AuditRecord::new(AuditKind::GrantIssue, self.now())
            .with("grant_id", id.as_str())
            .with("granter", granter)
            .with("grantee", grantee)
            .with("access", access.to_json())
            .with("event", event);
        if let Some(at) = expires_at {
            rec = rec.with("expires_at", at);
        }
        self.record_audit(tx, ctx, rec)?;
        Ok(id)
    }

    /// Issues the install's grant of everything to the owner in `tx`,
    /// unless a live one stands.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn ensure_root_grant_in(&self, tx: &Transaction<'_>, ctx: &AuditCtx) -> Result<()> {
        let stands: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM access_grants
                            WHERE granter = ?1 AND grantee = ?2 AND ended_at IS NULL)",
            params![INSTANCE, OWNER],
            |r| r.get(0),
        )?;
        if !stands {
            self.issue_grant_in(tx, ctx, INSTANCE, OWNER, &Caps::All, EVENT_INSTALL, None)?;
        }
        Ok(())
    }

    /// Ends, in `tx`, the live grants `which` selects (a condition on
    /// `access_grants`, with `arg` as its `?1`), each journaled
    /// `grant.revoke` with `by` `reason`: how many.
    ///
    /// # Errors
    /// The store's.
    fn end_grants_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        which: &str,
        arg: &str,
        reason: &str,
    ) -> Result<usize> {
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT id FROM access_grants WHERE ended_at IS NULL AND ({which}) ORDER BY id"
            ))?;
            stmt.query_map(params![arg], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let now = self.now();
        for id in &ids {
            tx.execute(
                "UPDATE access_grants SET ended_at = ?2, end_reason = ?3 WHERE id = ?1",
                params![id, now, reason],
            )?;
            let rec = AuditRecord::new(AuditKind::GrantRevoke, now.as_str())
                .with("grant_id", id.as_str())
                .with("by", reason);
            self.record_audit(tx, ctx, rec)?;
        }
        Ok(ids.len())
    }

    /// Ends, in `tx`, every live grant `holder` holds or issued: how many.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn end_grants_of_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        holder: &str,
        reason: &str,
    ) -> Result<usize> {
        self.end_grants_in(tx, ctx, "grantee = ?1 OR granter = ?1", holder, reason)
    }

    /// Ends, in `tx`, every live grant a holder whose name starts with
    /// `prefix` holds or issued: how many.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn end_grants_of_kind_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        prefix: &str,
        reason: &str,
    ) -> Result<usize> {
        self.end_grants_in(
            tx,
            ctx,
            "substr(grantee, 1, length(?1)) = ?1 OR substr(granter, 1, length(?1)) = ?1",
            prefix,
            reason,
        )
    }

    /// Revokes grant `id`, as `ctx`: true when a live one ended. What its
    /// grantee holds, and every holder after it, is less from the next
    /// read ([`Store::holder_caps`]).
    ///
    /// # Errors
    /// The store's.
    pub fn revoke_access_grant(&self, ctx: &AuditCtx, id: &str) -> Result<bool> {
        self.with_tx(|tx| Ok(self.end_grants_in(tx, ctx, "id = ?1", id, END_REVOKED)? > 0))
    }

    /// Every live grant: not ended, not past its expiry.
    ///
    /// # Errors
    /// The store's, or `invalid_rights` for an access it cannot read back.
    pub fn live_grants(&self) -> Result<Vec<Grant>> {
        let rows: Vec<(String, String, String, String, Option<String>)> = self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, granter, grantee, access_json, parent FROM access_grants
                 WHERE ended_at IS NULL AND (expires_at IS NULL OR expires_at > ?1)
                 ORDER BY issued_at, id",
            )?;
            let rows = stmt
                .query_map(params![self.now()], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        rows.into_iter()
            .map(|(id, granter, grantee, access, parent)| {
                let access = serde_json::from_str(&access)
                    .map_err(|_| {
                        clax_core::CoreError::invalid(
                            "invalid_rights",
                            "a stored grant's access does not parse",
                        )
                    })
                    .and_then(|v| Caps::parse(&v))?;
                Ok(Grant {
                    id,
                    granter,
                    grantee,
                    access,
                    parent,
                })
            })
            .collect()
    }

    /// What `holder` holds now: the union of what the live grants reaching
    /// it convey ([`clax_core::grants::caps`]).
    ///
    /// # Errors
    /// [`Store::live_grants`]'s.
    pub fn holder_caps(&self, holder: &str) -> Result<Caps> {
        Ok(clax_core::grants::caps(holder, &self.live_grants()?))
    }

    /// Issues what a build from before the grant graph implied: for each
    /// live owner browser session no live grant names, the owner's grant
    /// of everything to it (and the install's to the owner). How many it
    /// issued, each as Clax itself; none where no such session is, a
    /// hosted daemon among them.
    ///
    /// # Errors
    /// The store's.
    pub fn backfill_browser_grants(&self) -> Result<usize> {
        self.with_tx(|tx| {
            let missing: Vec<(String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT s.sha256, s.expires_at FROM owner_browser_sessions s
                     WHERE s.ended_at IS NULL AND s.expires_at > ?1
                       AND NOT EXISTS (SELECT 1 FROM access_grants g
                                       WHERE g.grantee = 'browser:' || s.sha256)",
                )?;
                stmt.query_map(params![self.now()], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if missing.is_empty() {
                return Ok(0);
            }
            self.ensure_root_grant_in(tx, &AuditCtx::DAEMON)?;
            for (sha256, expires_at) in &missing {
                self.issue_grant_in(
                    tx,
                    &AuditCtx::DAEMON,
                    OWNER,
                    &browser_holder(sha256),
                    &Caps::All,
                    EVENT_MIGRATION,
                    Some(expires_at),
                )?;
            }
            Ok(missing.len())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::browser_login::OWNER_SESSION_TTL_SECS;
    use clax_core::audit::Via;
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn store(clock: Arc<ManualClock>) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open_with_clock(&home, clock).unwrap();
        (dir, st)
    }

    #[test]
    fn a_browser_holds_what_its_sign_in_granted_until_it_ends_or_expires() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock.clone());
        assert!(st.live_grants().unwrap().is_empty(), "nothing is implied");
        let a = browser_holder(&st.open_owner_session(Via::Shell).unwrap().live.sha256);
        let b = browser_holder(&st.open_owner_session(Via::Shell).unwrap().live.sha256);
        // One grant from the install to the owner, one from the owner to
        // each browser.
        let live = st.live_grants().unwrap();
        assert_eq!(live.len(), 3);
        assert_eq!(
            (live[0].granter.as_str(), live[0].grantee.as_str()),
            (INSTANCE, OWNER)
        );
        assert!(st.holder_caps(&a).unwrap().is_all());
        assert!(st.holder_caps("browser:never-signed-in").unwrap().is_none());
        // Signed out: its grant ended, the other browser's stands.
        assert!(
            st.end_owner_session(&AuditCtx::DAEMON, a.strip_prefix("browser:").unwrap())
                .unwrap()
        );
        assert!(st.holder_caps(&a).unwrap().is_none());
        assert!(st.holder_caps(&b).unwrap().is_all());
        clock.advance(OWNER_SESSION_TTL_SECS);
        assert!(st.holder_caps(&b).unwrap().is_none(), "past its expiry");
        assert!(st.holder_caps(OWNER).unwrap().is_all());
    }

    #[test]
    fn revoking_the_owners_grant_leaves_every_browser_with_nothing() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let a = browser_holder(&st.open_owner_session(Via::Shell).unwrap().live.sha256);
        let root = st.live_grants().unwrap().remove(0);
        assert!(st.revoke_access_grant(&AuditCtx::DAEMON, &root.id).unwrap());
        assert!(!st.revoke_access_grant(&AuditCtx::DAEMON, &root.id).unwrap());
        // The browser's own grant is untouched and conveys nothing.
        assert_eq!(st.live_grants().unwrap().len(), 1);
        assert!(st.holder_caps(&a).unwrap().is_none());
        // The next sign-in issues the install's grant again, and both
        // browsers hold what they were given.
        let b = browser_holder(&st.open_owner_session(Via::Shell).unwrap().live.sha256);
        assert!(st.holder_caps(&a).unwrap().is_all());
        assert!(st.holder_caps(&b).unwrap().is_all());
    }

    #[test]
    fn ending_every_session_ends_every_browsers_grant() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let a = browser_holder(&st.open_owner_session(Via::Shell).unwrap().live.sha256);
        st.open_owner_session(Via::Shell).unwrap();
        assert_eq!(st.end_all_owner_sessions(&AuditCtx::DAEMON).unwrap(), 2);
        assert!(st.holder_caps(&a).unwrap().is_none());
        let live = st.live_grants().unwrap();
        assert_eq!(live.len(), 1, "the owner's own: {live:?}");
    }

    #[test]
    fn a_session_from_before_the_graph_is_granted_what_it_had() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        assert_eq!(st.backfill_browser_grants().unwrap(), 0);
        assert!(st.live_grants().unwrap().is_empty(), "no session, no grant");
        let sha256 = st.open_owner_session(Via::Shell).unwrap().live.sha256;
        // As an earlier build left it: the session, and no grant.
        st.with_tx(|tx| Ok(tx.execute("DELETE FROM access_grants", [])?))
            .unwrap();
        assert!(st.holder_caps(&browser_holder(&sha256)).unwrap().is_none());
        assert_eq!(st.backfill_browser_grants().unwrap(), 1);
        assert!(st.holder_caps(&browser_holder(&sha256)).unwrap().is_all());
        assert_eq!(st.backfill_browser_grants().unwrap(), 0, "once");
    }

    #[test]
    fn every_grant_issued_or_ended_is_journaled() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let kinds = |st: &Store| -> Vec<(String, serde_json::Value)> {
            st.with_read(|c| {
                Ok(c.prepare(
                    "SELECT kind, body FROM audit_events
                     WHERE kind IN ('grant.issue', 'grant.revoke') ORDER BY seq",
                )?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap()
            .into_iter()
            .map(|(k, b)| (k, serde_json::from_str(&b).unwrap()))
            .collect()
        };
        let sha256 = st.open_owner_session(Via::Shell).unwrap().live.sha256;
        let issued = kinds(&st);
        assert_eq!(issued.len(), 2, "{issued:?}");
        assert_eq!(issued[0].0, "grant.issue");
        assert_eq!(issued[0].1["granter"], INSTANCE);
        assert_eq!(issued[0].1["event"], EVENT_INSTALL);
        assert_eq!(issued[1].1["grantee"], browser_holder(&sha256));
        assert_eq!(issued[1].1["access"], "*");
        assert_eq!(issued[1].1["event"], EVENT_SIGNIN);
        assert!(issued[1].1["expires_at"].is_string());
        assert!(st.end_owner_session(&AuditCtx::DAEMON, &sha256).unwrap());
        let after = kinds(&st);
        assert_eq!(after.len(), 3, "{after:?}");
        assert_eq!(after[2].0, "grant.revoke");
        assert_eq!(after[2].1["grant_id"], issued[1].1["grant_id"]);
        assert_eq!(after[2].1["by"], END_HOLDER_ENDED);
    }
}
