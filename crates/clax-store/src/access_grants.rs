//! The grant graph, as the store keeps it: every permission a recorded
//! edge from a granter to a receiver ([`clax_core::grants`] has the rule
//! that reads them).
//!
//! - A **grant** is a row of `access_grants`: who gave it, to whom
//!   ([`Party`], by its name), the access it carries ([`Capabilities`], as
//!   [`Capabilities::to_json`]), the grant it is derived from when it has one, the
//!   event that issued it, and when it expires. It is **live** while it is
//!   not past its expiry; a grant that ends leaves the table, and the
//!   journal keeps that it was.
//! - Nothing holds anything but through these rows: a holder no live
//!   grant reaches holds nothing ([`Store::capabilities_of`]).
//! - Every grant issued is journaled `grant.issue` (`grant_id`, `granter`,
//!   `receiver`, `access`, `event`, and `expires_at` when it has one) and
//!   every one ended `grant.revoke` (`grant_id`, and `by`: why it ended),
//!   in the transaction that changes it.
//! - Whoever keeps what holders hold in memory hears of every committed
//!   change to the graph ([`Store::set_grants_listener`]), before the
//!   write that made it returns.
//!
//! On a local daemon the grants so far are the install's to the owner
//! ([`Store::ensure_root_grant`], issued when the daemon first starts on
//! the home) and the owner's to each browser that signed in
//! ([`crate::browser_login`]). A hosted daemon writes none yet.

use super::Store;
use clax_core::Result;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord, SystemReason};
use clax_core::grants::{Capabilities, Grant, Party};
use rusqlite::{Transaction, params};
use std::sync::atomic::Ordering;

/// The event of the install's grant to the owner, issued on a new home.
pub const EVENT_INSTALL: &str = "install";
/// The event of a grant issued at a sign-in.
pub const EVENT_SIGNIN: &str = "signin";
/// The event of a grant issued for what an earlier build implied.
pub const EVENT_MIGRATION: &str = "migration";

/// Why a grant ended: its holder did (a sign-out, `clax logout`).
pub const END_RECEIVER_ENDED: &str = "receiver_ended";
/// Why a grant ended: whoever may revoke it did.
pub const END_REVOKED: &str = "revoked";
/// Why a grant ended: it passed its expiry.
pub const END_EXPIRED: &str = "expired";
/// Why a grant ended: the grant it was derived from did.
pub const END_PARENT_ENDED: &str = "parent_ended";

impl Store {
    /// Installs `f`, called after each committed write that issued or
    /// ended a grant, on the committing thread once the writer is released
    /// and before the write returns to its caller: what holders hold is
    /// read again there, so no request that starts after a change sees
    /// what stood before it. Replaces any earlier listener.
    pub fn set_grants_listener(&self, f: impl Fn(&Store) + Send + Sync + 'static) {
        *self.grants_listener.write().unwrap() = Some(std::sync::Arc::new(f));
    }

    /// Issues a grant in `tx`, as `ctx`: its ID.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn issue_grant_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        granter: &Party,
        receiver: &Party,
        access: &Capabilities,
        event: &str,
        expires_at: Option<&str>,
    ) -> Result<String> {
        let id = format!("acg_{}", clax_core::new_ulid());
        let (granter, receiver) = (granter.name(), receiver.name());
        tx.execute(
            "INSERT INTO access_grants (id, granter, receiver, access_json, event, issued_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                granter,
                receiver,
                access.to_json().to_string(),
                event,
                self.now(),
                expires_at
            ],
        )?;
        let mut rec = AuditRecord::new(AuditKind::GrantIssue, self.now())
            .with("grant_id", id.as_str())
            .with("granter", granter)
            .with("receiver", receiver)
            .with("access", access.to_json())
            .with("event", event);
        if let Some(at) = expires_at {
            rec = rec.with("expires_at", at);
        }
        self.record_audit(tx, ctx, rec)?;
        self.grants_changed.store(true, Ordering::Relaxed);
        Ok(id)
    }

    /// Issues the install's grant of everything to the owner, unless one
    /// stands: true when it issued one. A local daemon calls it as it
    /// starts, so the grant is issued when a home is first served.
    ///
    /// With it the owner grants everything to this machine's own programs
    /// ([`Party::Machine`], the daemon token's) and to the Clax app's own
    /// frame ([`Party::AppFrame`]).
    ///
    /// On a home an earlier build made (one that holds a session, an
    /// artifact or a viewer already) its event is [`EVENT_MIGRATION`], and
    /// with it each live owner browser session is granted what it had: the
    /// owner's grant of everything, as Clax itself. That happens here and
    /// only here, so a session whose grant is later revoked is never
    /// granted again by a restart. On a new home the event is
    /// [`EVENT_INSTALL`].
    ///
    /// # Errors
    /// The store's.
    pub fn ensure_root_grant(&self) -> Result<bool> {
        self.with_tx(|tx| self.ensure_root_grant_in(tx))
    }

    /// [`Store::ensure_root_grant`] in `tx`.
    pub(crate) fn ensure_root_grant_in(&self, tx: &Transaction<'_>) -> Result<bool> {
        let stands: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM access_grants WHERE granter = ?1 AND receiver = ?2)",
            params![Party::Instance.name(), Party::Owner.name()],
            |r| r.get(0),
        )?;
        if stands {
            return Ok(false);
        }
        let served_before: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM owner_browser_sessions)
                 OR EXISTS (SELECT 1 FROM artifacts)
                 OR EXISTS (SELECT 1 FROM viewers)",
            [],
            |r| r.get(0),
        )?;
        let event = if served_before {
            EVENT_MIGRATION
        } else {
            EVENT_INSTALL
        };
        self.issue_grant_in(
            tx,
            &AuditCtx::DAEMON,
            &Party::Instance,
            &Party::Owner,
            &Capabilities::All,
            event,
            None,
        )?;
        // The owner's grants to what is the owner's by being on this
        // machine: its own programs, which hold the daemon token, and the
        // Clax app's own frame. Each holds all the owner does.
        for receiver in [Party::Machine, Party::AppFrame] {
            self.issue_grant_in(
                tx,
                &AuditCtx::DAEMON,
                &Party::Owner,
                &receiver,
                &Capabilities::All,
                event,
                None,
            )?;
        }
        // What an earlier build's sessions implied: each live one that no
        // grant names holds all the owner does.
        let ungranted: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT s.sha256, s.expires_at FROM owner_browser_sessions s
                 WHERE s.ended_at IS NULL AND s.expires_at > ?1
                   AND NOT EXISTS (SELECT 1 FROM access_grants g
                                   WHERE g.receiver = ?2 || s.sha256)",
            )?;
            stmt.query_map(params![self.now(), Party::BROWSER_PREFIX], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (sha256, expires_at) in &ungranted {
            self.issue_grant_in(
                tx,
                &AuditCtx::DAEMON,
                &Party::Owner,
                &Party::Browser(sha256.clone()),
                &Capabilities::All,
                EVENT_MIGRATION,
                Some(expires_at),
            )?;
        }
        Ok(true)
    }

    /// Ends, in `tx`, the grants `which` selects (a condition on
    /// `access_grants`, with `arg` as its `?1`): each is journaled
    /// `grant.revoke` with `by` `reason` and leaves the table. How many.
    ///
    /// # Errors
    /// The store's.
    fn end_grants_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        which: Which,
        arg: &str,
        reason: &str,
    ) -> Result<usize> {
        let mut ids: Vec<(String, &str)> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT id FROM access_grants WHERE {} ORDER BY id",
                which.sql()
            ))?;
            stmt.query_map(params![arg], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?
                .into_iter()
                .map(|id| (id, reason))
                .collect()
        };
        // A grant derived from one that ends, ends with it.
        let mut at = 0;
        while at < ids.len() {
            let derived: Vec<String> = tx
                .prepare("SELECT id FROM access_grants WHERE parent = ?1 ORDER BY id")?
                .query_map(params![ids[at].0], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in derived {
                if !ids.iter().any(|(have, _)| *have == id) {
                    ids.push((id, END_PARENT_ENDED));
                }
            }
            at += 1;
        }
        let now = self.now();
        // The derived ones first: each names its parent's row.
        for (id, by) in ids.iter().rev() {
            tx.execute("DELETE FROM access_grants WHERE id = ?1", params![id])?;
            let rec = AuditRecord::new(AuditKind::GrantRevoke, now.as_str())
                .with("grant_id", id.as_str())
                .with("by", *by);
            self.record_audit(tx, ctx, rec)?;
        }
        if !ids.is_empty() {
            self.grants_changed.store(true, Ordering::Relaxed);
        }
        Ok(ids.len())
    }

    /// Ends, in `tx`, every grant `holder` holds or issued: how many.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn end_grants_of_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        holder: &Party,
        reason: &str,
    ) -> Result<usize> {
        self.end_grants_in(tx, ctx, Which::Of, &holder.name(), reason)
    }

    /// Ends, in `tx`, every grant an owner browser session holds or
    /// issued: how many.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn end_browser_grants_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        reason: &str,
    ) -> Result<usize> {
        self.end_grants_in(tx, ctx, Which::Named, Party::BROWSER_PREFIX, reason)
    }

    /// Ends, in `tx`, every grant past its expiry, as Clax itself
    /// ([`END_EXPIRED`]): how many. A grant past its expiry conveys
    /// nothing whether or not this has run; this records that it ended.
    ///
    /// # Errors
    /// The store's.
    pub(crate) fn end_expired_grants_in(&self, tx: &Transaction<'_>) -> Result<usize> {
        const EXPIRY: AuditCtx = AuditCtx::system(SystemReason::Expiry);
        self.end_grants_in(tx, &EXPIRY, Which::Expired, &self.now(), END_EXPIRED)
    }

    /// Revokes grant `id`, as `ctx`: true when one ended. What its receiver
    /// holds, and every holder after it, is less before this returns
    /// ([`Store::set_grants_listener`]).
    ///
    /// # Errors
    /// The store's; `root_grant` (400) for the install's grant to the
    /// owner, which no request ends: everything else hangs from it; and
    /// `machine_grant` (400) for this machine's own.
    pub fn revoke_access_grant(&self, ctx: &AuditCtx, id: &str) -> Result<bool> {
        self.with_tx(|tx| {
            let root: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM access_grants WHERE id = ?1 AND granter = ?2)",
                params![id, Party::Instance.name()],
                |r| r.get(0),
            )?;
            if root {
                return Err(clax_core::CoreError::invalid(
                    "root_grant",
                    "the install's grant to the owner is not revoked by request",
                ));
            }
            // Nothing can issue this machine's own grant again yet, and
            // without it no `clax` command reaches the daemon.
            let machine: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM access_grants WHERE id = ?1 AND receiver = ?2)",
                params![id, Party::Machine.name()],
                |r| r.get(0),
            )?;
            if machine {
                return Err(clax_core::CoreError::invalid(
                    "machine_grant",
                    "this machine's own grant is not revoked by request: nothing could grant it again",
                ));
            }
            Ok(self.end_grants_in(tx, ctx, Which::Id, id, END_REVOKED)? > 0)
        })
    }

    /// Every live grant: not past its expiry.
    ///
    /// # Errors
    /// The store's, or `invalid_rights` for an access it cannot read back.
    pub fn live_grants(&self) -> Result<Vec<Grant>> {
        let rows: Vec<(String, String, String, String, Option<String>)> = self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, granter, receiver, access_json, parent FROM access_grants
                 WHERE expires_at IS NULL OR expires_at > ?1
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
            .map(|(id, granter, receiver, access, parent)| {
                let access = serde_json::from_str(&access)
                    .map_err(|_| {
                        clax_core::CoreError::invalid(
                            "invalid_rights",
                            "a stored grant's access does not parse",
                        )
                    })
                    .and_then(|v| Capabilities::parse(&v))?;
                Ok(Grant {
                    id,
                    granter: Party::parse(&granter),
                    receiver: Party::parse(&receiver),
                    access,
                    parent,
                })
            })
            .collect()
    }

    /// Every live grant as it is listed: with the event that issued it,
    /// when, and its expiry.
    ///
    /// # Errors
    /// [`Store::live_grants`]'s.
    pub fn access_grants(&self) -> Result<Vec<ListedGrant>> {
        let about: std::collections::HashMap<String, (String, String, Option<String>)> = self
            .with_read(|c| {
                let mut stmt =
                    c.prepare("SELECT id, event, issued_at, expires_at FROM access_grants")?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })?;
        Ok(self
            .live_grants()?
            .into_iter()
            .filter_map(|g| {
                let (event, issued_at, expires_at) = about.get(&g.id)?.clone();
                Some(ListedGrant {
                    id: g.id,
                    granter: g.granter,
                    receiver: g.receiver,
                    access: g.access,
                    parent: g.parent,
                    event,
                    issued_at,
                    expires_at,
                })
            })
            .collect())
    }

    /// What `holder` holds now: the union of what the live grants reaching
    /// it convey ([`clax_core::grants::capabilities`]).
    ///
    /// # Errors
    /// [`Store::live_grants`]'s.
    pub fn capabilities_of(&self, holder: &Party) -> Result<Capabilities> {
        Ok(clax_core::grants::capabilities(
            holder,
            &self.live_grants()?,
        ))
    }
}

/// A live grant as [`Store::access_grants`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedGrant {
    pub id: String,
    pub granter: Party,
    pub receiver: Party,
    pub access: Capabilities,
    pub parent: Option<String>,
    /// The event that issued it ([`EVENT_INSTALL`], [`EVENT_SIGNIN`],
    /// [`EVENT_MIGRATION`]).
    pub event: String,
    pub issued_at: String,
    pub expires_at: Option<String>,
}

/// Which grants [`Store::end_grants_in`] ends, by its one argument.
#[derive(Clone, Copy)]
enum Which {
    /// The grant with that ID.
    Id,
    /// Those the party of that name holds or issued.
    Of,
    /// Those a party whose name starts with it holds or issued.
    Named,
    /// Those whose expiry is at or before that time.
    Expired,
}

impl Which {
    fn sql(self) -> &'static str {
        match self {
            Which::Id => "id = ?1",
            Which::Of => "receiver = ?1 OR granter = ?1",
            Which::Named => {
                "substr(receiver, 1, length(?1)) = ?1 OR substr(granter, 1, length(?1)) = ?1"
            }
            Which::Expired => "expires_at IS NOT NULL AND expires_at <= ?1",
        }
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

    /// A store on a new home, as a local daemon leaves it once it has
    /// started: the install's grant to the owner issued.
    fn store(clock: Arc<ManualClock>) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open_with_clock(&home, clock).unwrap();
        assert!(st.ensure_root_grant().unwrap());
        (dir, st)
    }

    fn sign_in(st: &Store) -> Party {
        Party::Browser(st.open_owner_session(Via::Shell).unwrap().live.sha256)
    }

    fn journal(st: &Store) -> Vec<(String, serde_json::Value)> {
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
    }

    #[test]
    fn nothing_is_held_but_by_a_grant() {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open(&home).unwrap();
        assert!(st.live_grants().unwrap().is_empty(), "nothing is implied");
        // A session with no grant behind the owner holds nothing.
        let browser = sign_in(&st);
        assert!(st.capabilities_of(&browser).unwrap().is_none());
        assert!(st.capabilities_of(&Party::Owner).unwrap().is_none());
        // The install's grant, issued once, on a new home.
        assert!(st.ensure_root_grant().unwrap());
        assert!(!st.ensure_root_grant().unwrap());
        assert!(st.capabilities_of(&browser).unwrap().is_all());
        assert_eq!(
            journal(&st)[1].1["event"],
            EVENT_MIGRATION,
            "a home that held a session"
        );
    }

    #[test]
    fn a_browser_holds_what_its_sign_in_granted_until_it_ends_or_expires() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock.clone());
        let (a, b) = (sign_in(&st), sign_in(&st));
        // One grant from the install to the owner; from the owner, one to
        // this machine, one to the app's frame and one to each browser.
        let live = st.live_grants().unwrap();
        assert_eq!(live.len(), 5);
        assert_eq!(
            (&live[0].granter, &live[0].receiver),
            (&Party::Instance, &Party::Owner)
        );
        assert!(st.capabilities_of(&a).unwrap().is_all());
        let never = Party::Browser("never-signed-in".into());
        assert!(st.capabilities_of(&never).unwrap().is_none());
        // Signed out: its grant ended, the other browser's stands.
        let Party::Browser(sha256) = &a else {
            unreachable!()
        };
        assert!(st.end_owner_session(&AuditCtx::DAEMON, sha256).unwrap());
        assert!(st.capabilities_of(&a).unwrap().is_none());
        assert!(st.capabilities_of(&b).unwrap().is_all());
        clock.advance(OWNER_SESSION_TTL_SECS);
        assert!(st.capabilities_of(&b).unwrap().is_none(), "past its expiry");
        assert!(st.capabilities_of(&Party::Owner).unwrap().is_all());
    }

    #[test]
    fn a_grant_past_its_expiry_is_ended_and_journaled_at_the_next_sign_in() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock.clone());
        sign_in(&st);
        clock.advance(OWNER_SESSION_TTL_SECS);
        assert_eq!(
            st.live_grants().unwrap().len(),
            3,
            "the owner's, the machine's and the frame's"
        );
        let rows = |st: &Store| -> i64 {
            st.with_read(|c| {
                Ok(c.query_row("SELECT count(*) FROM access_grants", [], |r| r.get(0))?)
            })
            .unwrap()
        };
        assert_eq!(rows(&st), 4, "not yet swept");
        sign_in(&st);
        assert_eq!(rows(&st), 4, "the expired one left as the new one came");
        let ended: Vec<_> = journal(&st)
            .into_iter()
            .filter(|(k, _)| k == "grant.revoke")
            .collect();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].1["by"], END_EXPIRED);
    }

    #[test]
    fn a_revoked_grant_conveys_nothing_and_the_installs_is_not_revoked() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let (a, b) = (sign_in(&st), sign_in(&st));
        let live = st.live_grants().unwrap();
        let to_a = live.iter().find(|g| g.receiver == a).unwrap();
        assert!(st.revoke_access_grant(&AuditCtx::DAEMON, &to_a.id).unwrap());
        assert!(!st.revoke_access_grant(&AuditCtx::DAEMON, &to_a.id).unwrap());
        assert!(st.capabilities_of(&a).unwrap().is_none());
        assert!(st.capabilities_of(&b).unwrap().is_all());
        let root = live.iter().find(|g| g.granter == Party::Instance).unwrap();
        let refused = st.revoke_access_grant(&AuditCtx::DAEMON, &root.id);
        assert!(
            matches!(&refused, Err(clax_core::CoreError::Invalid { code, .. }) if *code == "root_grant"),
            "{refused:?}"
        );
        assert!(st.capabilities_of(&b).unwrap().is_all());
        let machine = live.iter().find(|g| g.receiver == Party::Machine).unwrap();
        let refused = st.revoke_access_grant(&AuditCtx::DAEMON, &machine.id);
        assert!(
            matches!(&refused, Err(clax_core::CoreError::Invalid { code, .. }) if *code == "machine_grant"),
            "{refused:?}"
        );
        assert!(st.capabilities_of(&Party::Machine).unwrap().is_all());
    }

    #[test]
    fn a_grant_derived_from_one_that_ends_ends_with_it() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let browser = sign_in(&st);
        let to_browser = st
            .live_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.receiver == browser)
            .unwrap();
        let shell = Party::Other("shell:1".into());
        st.with_tx(|tx| {
            let id = st.issue_grant_in(
                tx,
                &AuditCtx::DAEMON,
                &browser,
                &shell,
                &Capabilities::All,
                EVENT_SIGNIN,
                None,
            )?;
            tx.execute(
                "UPDATE access_grants SET parent = ?2 WHERE id = ?1",
                params![id, to_browser.id],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(st.capabilities_of(&shell).unwrap().is_all());
        assert!(
            st.revoke_access_grant(&AuditCtx::DAEMON, &to_browser.id)
                .unwrap()
        );
        assert!(st.capabilities_of(&shell).unwrap().is_none());
        assert_eq!(
            st.live_grants().unwrap().len(),
            3,
            "the owner's, the machine's and the frame's"
        );
        let ended: Vec<_> = journal(&st)
            .into_iter()
            .filter(|(k, _)| k == "grant.revoke")
            .map(|(_, b)| b["by"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ended, [END_PARENT_ENDED, END_REVOKED]);
    }

    #[test]
    fn ending_every_session_ends_every_browsers_grant() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let a = sign_in(&st);
        sign_in(&st);
        assert_eq!(st.end_all_owner_sessions(&AuditCtx::DAEMON).unwrap(), 2);
        assert!(st.capabilities_of(&a).unwrap().is_none());
        let live = st.live_grants().unwrap();
        assert_eq!(
            live.len(),
            3,
            "the owner's, the machine's and the frame's: {live:?}"
        );
    }

    #[test]
    fn a_session_from_before_the_graph_is_granted_what_it_had_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("ax"));
        let st = Store::open(&home).unwrap();
        let (a, b) = (sign_in(&st), sign_in(&st));
        // As an earlier build left it: the sessions, and no grant.
        st.with_tx(|tx| Ok(tx.execute("DELETE FROM access_grants", [])?))
            .unwrap();
        assert!(st.capabilities_of(&a).unwrap().is_none());
        // The daemon's first start on the home.
        assert!(st.ensure_root_grant().unwrap());
        assert!(st.capabilities_of(&a).unwrap().is_all());
        let events: Vec<_> = journal(&st)
            .into_iter()
            .rev()
            .take(3)
            .map(|(_, b)| b["event"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            events, [EVENT_MIGRATION; 3],
            "the frame's and each session's, after the owner's and the machine's"
        );
        // A grant revoked after that is not issued again by a restart.
        let to_a = st
            .live_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.receiver == a)
            .unwrap();
        assert!(st.revoke_access_grant(&AuditCtx::DAEMON, &to_a.id).unwrap());
        assert!(!st.ensure_root_grant().unwrap());
        assert!(st.capabilities_of(&a).unwrap().is_none());
        assert!(st.capabilities_of(&b).unwrap().is_all());
    }

    #[test]
    fn every_grant_issued_or_ended_is_journaled() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let browser = sign_in(&st);
        let issued = journal(&st);
        assert_eq!(issued.len(), 4, "{issued:?}");
        assert_eq!(issued[0].0, "grant.issue");
        assert_eq!(issued[0].1["granter"], Party::Instance.name());
        assert_eq!(issued[0].1["event"], EVENT_INSTALL, "a new home");
        assert_eq!(issued[1].1["receiver"], Party::Machine.name());
        assert_eq!(issued[2].1["receiver"], Party::AppFrame.name());
        assert_eq!(issued[3].1["receiver"], browser.name());
        assert_eq!(issued[3].1["access"], "*");
        assert_eq!(issued[3].1["event"], EVENT_SIGNIN);
        assert!(issued[3].1["expires_at"].is_string());
        let Party::Browser(sha256) = &browser else {
            unreachable!()
        };
        assert!(st.end_owner_session(&AuditCtx::DAEMON, sha256).unwrap());
        let after = journal(&st);
        assert_eq!(after.len(), 5, "{after:?}");
        assert_eq!(after[4].0, "grant.revoke");
        assert_eq!(after[4].1["grant_id"], issued[3].1["grant_id"]);
        assert_eq!(after[4].1["by"], END_RECEIVER_ENDED);
    }

    #[test]
    fn a_listener_hears_of_each_committed_change_to_the_graph() {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let (_d, st) = store(clock);
        let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heard.clone();
        st.set_grants_listener(move |st| {
            log.lock().unwrap().push(st.live_grants().unwrap().len());
        });
        let browser = sign_in(&st);
        // A write that touches no grant is not heard.
        st.create_login_code().unwrap();
        let Party::Browser(sha256) = &browser else {
            unreachable!()
        };
        st.end_owner_session(&AuditCtx::DAEMON, sha256).unwrap();
        // Each time with the graph as the change left it.
        assert_eq!(*heard.lock().unwrap(), [4, 3]);
    }
}
