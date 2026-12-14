//! How a browser on a local daemon becomes the owner's: a one-use login
//! code, made by a holder of the daemon token, opens an owner browser
//! session for the browser that redeems it.
//!
//! - A **login code** ([`Store::create_login_code`]) is [`LOGIN_CODE_PREFIX`]
//!   and 32 random bytes, good for [`LOGIN_CODE_TTL_SECS`] and redeemable
//!   once ([`Store::redeem_login_code`]).
//! - An **owner browser session** ([`Store::open_owner_session`]) is two
//!   secrets: its cookie, [`OWNER_SESSION_PREFIX`] and 32 random bytes, the
//!   value of the owner and events cookies; and its proof,
//!   [`OWNER_PROOF_PREFIX`] and 32 random bytes, which the browser keeps in
//!   its origin's storage (port included) and sends beside the cookie. It
//!   is good for [`OWNER_SESSION_TTL_SECS`] from when it opened unless
//!   ended first ([`Store::end_owner_session`], or every one at once,
//!   [`Store::end_all_owner_sessions`]). It names no viewer row: it is the
//!   owner's whatever row the owner is.
//!
//! Only each secret's SHA-256 is stored. A hosted daemon writes none of
//! these: its browsers sign in through [`crate::hosted`].

use super::Store;
use crate::access_grants::{END_RECEIVER_ENDED, EVENT_SIGNIN};
use clax_core::Result;
use clax_core::audit::{AuditCtx, Via};
use clax_core::grants::{Capabilities, Party};
use clax_core::secret::{self, Secret, sha256_hex};
use rusqlite::{OptionalExtension, params};

/// How long a login code may be redeemed, from when it was made.
pub const LOGIN_CODE_TTL_SECS: i64 = 120;
/// How long an owner browser session lasts, from when it opened.
pub const OWNER_SESSION_TTL_SECS: i64 = 400 * 24 * 3600;
/// Prefix of a login code.
pub const LOGIN_CODE_PREFIX: &str = "cxi_";
/// Prefix of an owner browser session's cookie value.
pub const OWNER_SESSION_PREFIX: &str = "cxb_";
/// Prefix of an owner browser session's proof, the half of the session a
/// browser keeps in its origin's storage rather than in a cookie.
pub const OWNER_PROOF_PREFIX: &str = "cxp_";

/// A live owner browser session, as the daemon keeps it in memory: its
/// cookie's and its proof's SHA-256 (lowercase hex) and when it expires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveOwnerSession {
    pub sha256: String,
    pub proof_sha256: String,
    pub expires_at: String,
}

/// A newly opened owner browser session: its cookie value, its proof, and
/// its row's [`LiveOwnerSession`].
#[derive(Debug)]
pub struct OpenedOwnerSession {
    pub cookie: Secret,
    pub proof: Secret,
    pub live: LiveOwnerSession,
}

impl Store {
    /// A new login code, good for [`LOGIN_CODE_TTL_SECS`]. Codes past
    /// their time or spent are dropped first.
    ///
    /// # Errors
    /// The store's.
    pub fn create_login_code(&self) -> Result<Secret> {
        let code = secret::token(LOGIN_CODE_PREFIX);
        self.with_tx(|tx| {
            let now = self.now();
            tx.execute(
                "DELETE FROM login_codes WHERE expires_at <= ?1 OR used_at IS NOT NULL",
                params![now],
            )?;
            tx.execute(
                "INSERT INTO login_codes (sha256, created_at, expires_at) VALUES (?1, ?2, ?3)",
                params![code.sha256_hex(), now, self.later(LOGIN_CODE_TTL_SECS)],
            )?;
            Ok(())
        })?;
        Ok(code)
    }

    /// Spends login code `code`: true when it was live (made, unspent, and
    /// within [`LOGIN_CODE_TTL_SECS`]); false for one spent before, past
    /// its time, or never made (one answer for all). A live code presented
    /// is spent whatever happens next.
    ///
    /// # Errors
    /// The store's.
    pub fn redeem_login_code(&self, code: &str) -> Result<bool> {
        let hash = sha256_hex(code);
        self.with_tx(|tx| {
            let now = self.now();
            let expires: Option<String> = tx
                .query_row(
                    "SELECT expires_at FROM login_codes WHERE sha256 = ?1 AND used_at IS NULL",
                    params![hash],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(expires) = expires else {
                return Ok(false);
            };
            tx.execute(
                "UPDATE login_codes SET used_at = ?2 WHERE sha256 = ?1",
                params![hash, now],
            )?;
            Ok(expires > now)
        })
    }

    /// Opens an owner browser session: its cookie value, its proof, and its
    /// row's [`LiveOwnerSession`]. Sessions ended or past their time are
    /// dropped first.
    ///
    /// # Errors
    /// The store's.
    pub fn open_owner_session(&self, via: Via) -> Result<OpenedOwnerSession> {
        let cookie = secret::token(OWNER_SESSION_PREFIX);
        let proof = secret::token(OWNER_PROOF_PREFIX);
        let live = LiveOwnerSession {
            sha256: cookie.sha256_hex(),
            proof_sha256: proof.sha256_hex(),
            expires_at: self.later(OWNER_SESSION_TTL_SECS),
        };
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM owner_browser_sessions WHERE expires_at <= ?1 OR ended_at IS NOT NULL",
                params![self.now()],
            )?;
            tx.execute(
                "INSERT INTO owner_browser_sessions (sha256, proof_sha256, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![live.sha256, live.proof_sha256, self.now(), live.expires_at],
            )?;
            // What the session may do is this grant and nothing else: the
            // owner's, of all the owner holds, for as long as the session.
            // The grants of sessions past their time end as theirs begins.
            self.end_expired_grants_in(tx)?;
            let ctx = crate::viewers::owner_ctx_in(tx, via)?;
            self.issue_grant_in(
                tx,
                &ctx,
                &Party::Owner,
                &Party::Browser(live.sha256.clone()),
                &Capabilities::All,
                EVENT_SIGNIN,
                Some(&live.expires_at),
            )?;
            Ok(())
        })?;
        Ok(OpenedOwnerSession {
            cookie,
            proof,
            live,
        })
    }

    /// Every owner browser session neither ended nor expired.
    ///
    /// # Errors
    /// The store's.
    pub fn live_owner_sessions(&self) -> Result<Vec<LiveOwnerSession>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT sha256, proof_sha256, expires_at FROM owner_browser_sessions
                 WHERE ended_at IS NULL AND expires_at > ?1",
            )?;
            let rows = stmt
                .query_map(params![self.now()], |r| {
                    Ok(LiveOwnerSession {
                        sha256: r.get(0)?,
                        proof_sha256: r.get(1)?,
                        expires_at: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Ends the owner browser session whose cookie's SHA-256 is `sha256`:
    /// its cookies stand for no one from then on. True when a live one
    /// ended.
    ///
    /// # Errors
    /// The store's.
    pub fn end_owner_session(&self, ctx: &AuditCtx, sha256: &str) -> Result<bool> {
        self.with_tx(|tx| {
            self.end_grants_of_in(tx, ctx, &Party::Browser(sha256.into()), END_RECEIVER_ENDED)?;
            Ok(tx.execute(
                "UPDATE owner_browser_sessions SET ended_at = ?2 WHERE sha256 = ?1 AND ended_at IS NULL",
                params![sha256, self.now()],
            )? > 0)
        })
    }

    /// Ends every live owner browser session: no owner or events cookie
    /// any browser holds stands for anyone from then on. How many ended.
    ///
    /// # Errors
    /// The store's.
    pub fn end_all_owner_sessions(&self, ctx: &AuditCtx) -> Result<usize> {
        self.with_tx(|tx| {
            self.end_browser_grants_in(tx, ctx, END_RECEIVER_ENDED)?;
            Ok(tx.execute(
                "UPDATE owner_browser_sessions SET ended_at = ?1
                 WHERE ended_at IS NULL AND expires_at > ?1",
                params![self.now()],
            )?)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn store(clock: Arc<ManualClock>) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open_with_clock(&home, clock).unwrap();
        (dir, st)
    }

    #[test]
    fn a_login_code_is_spent_once_and_only_within_its_time() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock.clone());
        let code = st.create_login_code().unwrap();
        assert!(code.expose().starts_with(LOGIN_CODE_PREFIX));
        assert!(st.redeem_login_code(code.expose()).unwrap());
        assert!(!st.redeem_login_code(code.expose()).unwrap(), "spent");
        assert!(!st.redeem_login_code("cxi_never-made").unwrap());
        let late = st.create_login_code().unwrap();
        clock.advance(LOGIN_CODE_TTL_SECS);
        assert!(!st.redeem_login_code(late.expose()).unwrap(), "expired");
        // Only the hash is kept.
        let kept: Vec<String> = st
            .with_read(|c| {
                Ok(c.prepare("SELECT sha256 FROM login_codes")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        assert!(kept.iter().all(|h| !h.starts_with(LOGIN_CODE_PREFIX)));
    }

    #[test]
    fn an_owner_session_lives_until_it_ends_or_expires() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock.clone());
        let opened = st.open_owner_session(Via::Shell).unwrap();
        let (cookie, proof, live) = (opened.cookie, opened.proof, opened.live);
        assert!(cookie.expose().starts_with(OWNER_SESSION_PREFIX));
        assert!(proof.expose().starts_with(OWNER_PROOF_PREFIX));
        assert_eq!(live.sha256, cookie.sha256_hex());
        assert_eq!(live.proof_sha256, proof.sha256_hex());
        assert_eq!(st.live_owner_sessions().unwrap(), vec![live.clone()]);
        let other = st.open_owner_session(Via::Shell).unwrap().live;
        assert!(
            st.end_owner_session(&AuditCtx::DAEMON, &live.sha256)
                .unwrap()
        );
        assert!(
            !st.end_owner_session(&AuditCtx::DAEMON, &live.sha256)
                .unwrap()
        );
        assert_eq!(st.live_owner_sessions().unwrap(), vec![other]);
        clock.advance(OWNER_SESSION_TTL_SECS);
        assert!(st.live_owner_sessions().unwrap().is_empty());
    }

    #[test]
    fn ending_every_owner_session_leaves_none_live() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let a = st.open_owner_session(Via::Shell).unwrap().live;
        st.open_owner_session(Via::Shell).unwrap();
        assert!(st.end_owner_session(&AuditCtx::DAEMON, &a.sha256).unwrap());
        assert_eq!(
            st.end_all_owner_sessions(&AuditCtx::DAEMON).unwrap(),
            1,
            "the one still live"
        );
        assert!(st.live_owner_sessions().unwrap().is_empty());
        assert_eq!(st.end_all_owner_sessions(&AuditCtx::DAEMON).unwrap(), 0);
    }
}
