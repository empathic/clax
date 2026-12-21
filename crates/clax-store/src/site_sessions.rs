//! Site sessions (migration 44): what lets a browser read a private
//! artifact on its own site host (`<id>.<site domain>`).
//!
//! - **A site code** is minted for someone who may read the artifact
//!   ([`Store::site_code_mint`]): by the shell for its frame, or by the
//!   public host's `/site-signin` for a top-level visit. It is good for
//!   [`SITE_CODE_TTL_SECS`] and for one redemption, on that artifact's host
//!   alone ([`Store::site_code_redeem`]), which makes a site session, and
//!   only beside the state it was minted for: a value the redeeming
//!   browser holds in a cookie of the site host, so a code minted for one
//!   browser signs no other in (login CSRF).
//! - **A site session** names its [`Holder`] for one artifact. It lasts
//!   [`SITE_SESSION_TTL_SECS`] from its last renewal, and a use renews it
//!   unless it was renewed within [`SITE_SESSION_RENEW_SECS`]: most uses
//!   write nothing, and a session unused for the difference of the two
//!   may have ended ([`Store::site_session`]; a socket open on it, as it
//!   is used: [`Store::site_session_renew`]). It ends with the browser session it was
//!   made from (`browser_sessions`), when it was made from one. Whether the
//!   holder may still read the artifact is not the store's to say: the
//!   caller checks it on every request.
//! - Codes and session IDs are 32 random bytes in base64url; only their
//!   SHA-256 is kept.

use super::Store;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::secret::{self, sha256_hex};
use clax_core::{ArtifactId, Result};
use rusqlite::{OptionalExtension, params};

/// How long a site code may be redeemed.
pub const SITE_CODE_TTL_SECS: i64 = 60;
/// How long a site session lasts unused.
pub const SITE_SESSION_TTL_SECS: i64 = 3600;
/// How often a use of a site session renews it at most: a request's
/// ([`Store::site_session_of_hash`]) and a socket's
/// ([`Store::site_session_renew`], throttled by its host). Well inside
/// [`SITE_SESSION_TTL_SECS`].
pub const SITE_SESSION_RENEW_SECS: i64 = 300;

/// The `remote_id` of a `push_approvals` row that approves opening its
/// artifact's site to the world rather than a push: an agent's request to
/// open one waits on the person's answer to its question, which is spent
/// once used, as a push's is ([`Store::create_push_approval`]).
pub const OPEN_TO_WORLD: &str = "site:world";

/// The `remote_id` of a `push_approvals` row that approves serving its
/// artifact's site with [`ContentSecurityPolicy::Unrestricted`], as
/// [`OPEN_TO_WORLD`] does opening it.
pub const UNRESTRICT_CSP: &str = "site:csp-unrestricted";

/// The `Content-Security-Policy` Clax sends on an artifact's own content
/// (`artifacts.content_security_policy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSecurityPolicy {
    /// `self` (every artifact's at first): a policy that holds its pages
    /// to their own site (`'self'`), and a service worker script request
    /// answered with Clax's own, which unregisters itself.
    SelfOnly,
    /// `unrestricted`: no source restrictions, only `frame-ancestors`, so
    /// a `<meta>` Content Security Policy of the page's own, if any, is the
    /// only one; the artifact may register its own service worker.
    Unrestricted,
}

/// What an artifact's content responses take their
/// `Content-Security-Policy` from ([`Store::site_policy`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SitePolicyRow {
    /// Its `Content-Security-Policy` setting.
    pub content_security_policy: ContentSecurityPolicy,
    /// Its active declaration (`{}` when it has none to read).
    pub capabilities: serde_json::Value,
}

/// [`Store::content_security_policy`] on `c`.
fn content_security_policy_in(
    c: &rusqlite::Connection,
    aid: &ArtifactId,
) -> Result<ContentSecurityPolicy> {
    let v: Option<String> = c
        .query_row(
            "SELECT coalesce(app.content_security_policy, a.content_security_policy)
               FROM artifacts a
               LEFT JOIN artifacts app
                 ON a.hidden = 1 AND a.draft_inherit_net = 1
                AND app.id = a.draft_of AND app.deleted_at IS NULL
              WHERE a.id = ?1 AND a.deleted_at IS NULL",
            params![aid.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.as_deref()
        .and_then(ContentSecurityPolicy::parse)
        .unwrap_or(ContentSecurityPolicy::SelfOnly))
}

impl ContentSecurityPolicy {
    /// Its value in `artifacts.content_security_policy` and the API:
    /// `self` or `unrestricted`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ContentSecurityPolicy::SelfOnly => "self",
            ContentSecurityPolicy::Unrestricted => "unrestricted",
        }
    }

    /// The policy named `v` ([`ContentSecurityPolicy::as_str`]), or `None`.
    #[must_use]
    pub fn parse(v: &str) -> Option<Self> {
        match v {
            "self" => Some(ContentSecurityPolicy::SelfOnly),
            "unrestricted" => Some(ContentSecurityPolicy::Unrestricted),
            _ => None,
        }
    }
}

/// Who a site code or session reads as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// The owner (the owner's browser, or the daemon token).
    Owner,
    /// A connected person, by public ID.
    Person(String),
    /// A guest, by public ID: reads while the artifact is shared by link.
    Guest(String),
    /// Someone with no session who opened the artifact by its link: reads
    /// while it is shared by link.
    Link,
}

impl Holder {
    pub(crate) fn parts(&self) -> (&'static str, Option<&str>) {
        match self {
            Holder::Owner => ("owner", None),
            Holder::Person(p) => ("person", Some(p)),
            Holder::Guest(g) => ("guest", Some(g)),
            Holder::Link => ("link", None),
        }
    }

    pub(crate) fn from_parts(kind: &str, holder: Option<String>) -> Option<Holder> {
        match (kind, holder) {
            ("owner", _) => Some(Holder::Owner),
            ("person", Some(p)) => Some(Holder::Person(p)),
            ("guest", Some(g)) => Some(Holder::Guest(g)),
            ("link", _) => Some(Holder::Link),
            _ => None,
        }
    }
}

/// Whether a code or session bound to `browser_session` (a browser
/// session's cookie SHA-256) may still be used: unbound, or its browser
/// session is live.
fn bound_session_live(st: &Store, browser_session: Option<&str>) -> Result<bool> {
    match browser_session {
        None => Ok(true),
        Some(b) => Ok(st.browser_session_of_hash(b)?.is_some()),
    }
}

/// A site code's row: its artifact, holder kind and holder, browser
/// session, whether it is partitioned, its state's SHA-256 and its expiry.
type CodeRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    bool,
    String,
    String,
);

/// A site code's row as a store keeps it: the code's SHA-256, never the
/// code. [`Store::site_code_new`] makes one without keeping it, so another
/// store of the same schema (an artifact's own, which serves its site) can
/// keep it ([`Store::site_code_put`]) and redeem the code there alone.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SiteCode {
    pub code_hash: String,
    pub artifact_id: String,
    pub holder_kind: String,
    pub holder: Option<String>,
    pub browser_session: Option<String>,
    pub partitioned: bool,
    pub state_hash: String,
    pub expires_at: String,
}

impl Store {
    /// A new site code for `holder` on artifact `aid`, bound to the browser
    /// session whose cookie's SHA-256 is `browser_session` (when made from
    /// one), whose session cookie is to be `partitioned`, redeemed only
    /// beside `state` (the redeeming browser's state cookie). Expired codes
    /// and sessions are swept as it is made.
    ///
    /// # Errors
    /// The database's.
    pub fn site_code_mint(
        &self,
        aid: &ArtifactId,
        holder: &Holder,
        browser_session: Option<&str>,
        partitioned: bool,
        state: &str,
    ) -> Result<String> {
        let (code, row) = self.site_code_new(aid, holder, browser_session, partitioned, state);
        self.site_code_put(&row)?;
        Ok(code)
    }

    /// [`Store::site_code_mint`]'s code and the row that redeems it, which
    /// this store does not keep: whichever store keeps the row
    /// ([`Store::site_code_put`]) redeems the code, and no other. It
    /// expires [`SITE_CODE_TTL_SECS`] from now by this store's clock.
    pub fn site_code_new(
        &self,
        aid: &ArtifactId,
        holder: &Holder,
        browser_session: Option<&str>,
        partitioned: bool,
        state: &str,
    ) -> (String, SiteCode) {
        let code = secret::token("");
        let (kind, who) = holder.parts();
        let row = SiteCode {
            code_hash: code.sha256_hex(),
            artifact_id: aid.as_str().to_string(),
            holder_kind: kind.to_string(),
            holder: who.map(str::to_string),
            browser_session: browser_session.map(str::to_string),
            partitioned,
            state_hash: sha256_hex(state),
            expires_at: clax_core::time::stamp(
                self.now_utc() + chrono::Duration::seconds(SITE_CODE_TTL_SECS),
            ),
        };
        (code.expose().to_string(), row)
    }

    /// Keeps site code `row` ([`Store::site_code_new`]), so its code
    /// redeems here; expired codes and sessions are swept as it is kept.
    ///
    /// # Errors
    /// The database's (a holder kind the table does not take among them).
    pub fn site_code_put(&self, row: &SiteCode) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM site_codes WHERE expires_at <= ?1",
                params![now],
            )?;
            tx.execute(
                "DELETE FROM site_sessions WHERE expires_at <= ?1",
                params![now],
            )?;
            tx.execute(
                "INSERT INTO site_codes (code_hash, artifact_id, holder_kind, holder,
                    browser_session, partitioned, state_hash, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    row.code_hash,
                    row.artifact_id,
                    row.holder_kind,
                    row.holder,
                    row.browser_session,
                    row.partitioned,
                    row.state_hash,
                    row.expires_at
                ],
            )?;
            Ok(())
        })
    }

    /// Redeems site code `code` on artifact `aid`'s host: the new site
    /// session's ID, its holder, and whether its cookie is partitioned.
    /// `None` for a code that is unknown, used, expired, another
    /// artifact's, presented without the state it was minted for (`state`,
    /// the request's state cookie), or bound to a browser session that has
    /// ended. A code is gone once presented, whatever the answer.
    ///
    /// # Errors
    /// The database's.
    pub fn site_code_redeem(
        &self,
        code: &str,
        aid: &ArtifactId,
        state: Option<&str>,
    ) -> Result<Option<(String, Holder, bool)>> {
        let hash = sha256_hex(code);
        let now = self.now();
        let row = self.with_tx(|tx| {
            let row: Option<CodeRow> = tx
                .query_row(
                    "SELECT artifact_id, holder_kind, holder, browser_session, partitioned,
                        state_hash, expires_at
                     FROM site_codes WHERE code_hash = ?1",
                    params![hash],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()?;
            tx.execute("DELETE FROM site_codes WHERE code_hash = ?1", params![hash])?;
            Ok(row)
        })?;
        let Some((artifact, kind, who, browser, partitioned, state_hash, expires)) = row else {
            return Ok(None);
        };
        let held = state.is_some_and(|s| {
            secret::constant_time_eq(sha256_hex(s).as_bytes(), state_hash.as_bytes())
        });
        if artifact != aid.as_str() || expires <= now || !held {
            return Ok(None);
        }
        let Some(holder) = Holder::from_parts(&kind, who.clone()) else {
            return Ok(None);
        };
        if !bound_session_live(self, browser.as_deref())? {
            return Ok(None);
        }
        let id = secret::token("");
        let expires = clax_core::time::stamp(
            self.now_utc() + chrono::Duration::seconds(SITE_SESSION_TTL_SECS),
        );
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO site_sessions (id_hash, artifact_id, holder_kind, holder,
                    browser_session, expires_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id.sha256_hex(),
                    aid.as_str(),
                    kind,
                    who,
                    browser,
                    expires,
                    now
                ],
            )?;
            Ok(())
        })?;
        Ok(Some((id.expose().to_string(), holder, partitioned)))
    }

    /// The holder of site session `id` on artifact `aid`'s host, renewing
    /// it for [`SITE_SESSION_TTL_SECS`] from now unless it was renewed
    /// within [`SITE_SESSION_RENEW_SECS`]; `None` when it is unknown,
    /// expired, another artifact's, or its browser session has ended.
    ///
    /// # Errors
    /// The database's.
    pub fn site_session(&self, id: &str, aid: &ArtifactId) -> Result<Option<Holder>> {
        self.site_session_of_hash(&sha256_hex(id), aid)
    }

    /// [`Store::site_session`] of the session whose ID's SHA-256 (lowercase
    /// hex) is `hash`: what the host of a socket opened on a site session
    /// checks it again by, holding no session ID. It renews the session
    /// too: a socket open on it is a use.
    ///
    /// # Errors
    /// The database's.
    pub fn site_session_of_hash(&self, hash: &str, aid: &ArtifactId) -> Result<Option<Holder>> {
        let now = self.now();
        let row: Option<(String, Option<String>, Option<String>, String)> =
            self.with_read(|c| {
                Ok(c.query_row(
                    "SELECT holder_kind, holder, browser_session, expires_at FROM site_sessions
                     WHERE id_hash = ?1 AND artifact_id = ?2 AND expires_at > ?3",
                    params![hash, aid.as_str(), now],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?)
            })?;
        let Some((kind, who, browser, expires_at)) = row else {
            return Ok(None);
        };
        if !bound_session_live(self, browser.as_deref())? {
            return Ok(None);
        }
        // Renewed within SITE_SESSION_RENEW_SECS: its expiry is later than
        // a renewal that long ago would have set, and nothing is written.
        let fresh = clax_core::time::stamp(
            self.now_utc()
                + chrono::Duration::seconds(SITE_SESSION_TTL_SECS - SITE_SESSION_RENEW_SECS),
        );
        if expires_at <= fresh {
            let expires = clax_core::time::stamp(
                self.now_utc() + chrono::Duration::seconds(SITE_SESSION_TTL_SECS),
            );
            self.with_tx(|tx| {
                tx.execute(
                    "UPDATE site_sessions SET expires_at = ?2 WHERE id_hash = ?1",
                    params![hash, expires],
                )?;
                Ok(())
            })?;
        }
        Ok(Holder::from_parts(&kind, who))
    }

    /// Renews the site session whose ID's SHA-256 is `hash` on artifact
    /// `aid`'s host for [`SITE_SESSION_TTL_SECS`] from now, unless it has
    /// expired: what a socket open on it does as it is used (its host
    /// throttles it to once per [`SITE_SESSION_RENEW_SECS`]). Whether its
    /// holder may still read is checked as ever, by
    /// [`Store::site_session_of_hash`] and the caller.
    ///
    /// # Errors
    /// The database's.
    pub fn site_session_renew(&self, hash: &str, aid: &ArtifactId) -> Result<()> {
        let now = self.now();
        let expires = clax_core::time::stamp(
            self.now_utc() + chrono::Duration::seconds(SITE_SESSION_TTL_SECS),
        );
        self.with_tx(|tx| {
            tx.execute(
                "UPDATE site_sessions SET expires_at = ?3
                 WHERE id_hash = ?1 AND artifact_id = ?2 AND expires_at > ?4",
                params![hash, aid.as_str(), expires, now],
            )?;
            Ok(())
        })
    }

    /// Whether artifact `aid`'s site is open to the world
    /// (`artifacts.site_access` is `world`); false for one that does not
    /// exist, and while its maker is revoked (their pages are taken down
    /// until they are reinstated, `crate::reach`).
    ///
    /// # Errors
    /// The database's.
    pub fn site_open_to_world(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            let v: Option<String> = c
                .query_row(
                    "SELECT a.site_access FROM artifacts a
                       LEFT JOIN viewers m ON m.public_id = a.person
                      WHERE a.id = ?1 AND a.deleted_at IS NULL AND m.person_revoked_at IS NULL",
                    params![aid.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(v.as_deref() == Some("world"))
        })
    }

    /// The live artifacts person `public_id` made whose sites are open to
    /// the world (whatever their maker's standing): what revoking them
    /// takes down.
    ///
    /// # Errors
    /// The database's.
    pub fn world_sites_made_by(&self, public_id: &str) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut q = c.prepare_cached(
                "SELECT id FROM artifacts
                  WHERE person = ?1 AND deleted_at IS NULL AND site_access = 'world'
                  ORDER BY id",
            )?;
            Ok(q.query_map(params![public_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })
    }

    /// Opens artifact `aid`'s site to the world (`world`) or closes it.
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist; the database's.
    pub fn set_site_open_to_world(&self, aid: &ArtifactId, world: bool) -> Result<()> {
        let access = if world { "world" } else { "private" };
        self.with_tx(|tx| {
            let n = tx.execute(
                "UPDATE artifacts SET site_access = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![aid.as_str(), access],
            )?;
            if n == 0 {
                return Err(clax_core::CoreError::NotFound);
            }
            Ok(())
        })
    }

    /// Artifact `aid`'s `Content-Security-Policy` setting
    /// (`artifacts.content_security_policy`); `self` for one that does not
    /// exist or is deleted. A draft of an app follows its live app's
    /// setting, as its network grants do (`net_grants::live_app_in`): a new
    /// app's draft, a draft made offline (a bundle update's check draft)
    /// and a draft whose app is gone keep their own, `self`.
    ///
    /// # Errors
    /// The database's.
    pub fn content_security_policy(&self, aid: &ArtifactId) -> Result<ContentSecurityPolicy> {
        self.with_read(|c| content_security_policy_in(c, aid))
    }

    /// What artifact `aid`'s content responses take their
    /// `Content-Security-Policy` from, in one read: its
    /// `Content-Security-Policy` setting ([`Store::content_security_policy`])
    /// and its active declaration ([`Store::capabilities_in_force`], whose
    /// `frame` says who may frame its live site and what it frames). The
    /// declaration is `{}` for an artifact that has none to read (missing,
    /// deleted, without a version, or one whose stored declaration does not
    /// parse): such an artifact frames nothing and is framed by the shell
    /// alone. A draft artifact (`hidden`, `POST /api/drafts`) is no live
    /// site: its declaration comes without `frame.share`, so only the shell
    /// frames it, whatever it declares; its `frame.sites` stays, held to its
    /// approval as its other capabilities are.
    ///
    /// # Errors
    /// The database's.
    pub fn site_policy(&self, aid: &ArtifactId) -> Result<SitePolicyRow> {
        self.with_read(|c| {
            let content_security_policy = content_security_policy_in(c, aid)?;
            let mut capabilities = match super::capability_approvals::in_force_in(c, aid) {
                Ok(v) => v,
                Err(clax_core::CoreError::NotFound | clax_core::CoreError::Corrupt { .. }) => {
                    serde_json::Value::Object(serde_json::Map::new())
                }
                Err(e) => return Err(e),
            };
            let draft: bool = c
                .query_row(
                    "SELECT hidden = 1 FROM artifacts WHERE id = ?1",
                    params![aid.as_str()],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false);
            if draft
                && let Some(frame) = capabilities
                    .get_mut("frame")
                    .and_then(serde_json::Value::as_object_mut)
            {
                frame.remove("share");
            }
            Ok(SitePolicyRow {
                content_security_policy,
                capabilities,
            })
        })
    }

    /// Sets artifact `aid`'s `Content-Security-Policy` setting to `policy`,
    /// recorded under `ctx` as `artifact.update` with
    /// `fields.content_security_policy` when it changes.
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist; the database's.
    pub fn set_content_security_policy(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        policy: ContentSecurityPolicy,
    ) -> Result<()> {
        let policy = policy.as_str();
        self.with_tx(|tx| {
            let before: Option<String> = tx
                .query_row(
                    "SELECT content_security_policy FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                    params![aid.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(before) = before else {
                return Err(clax_core::CoreError::NotFound);
            };
            if before == policy {
                return Ok(());
            }
            tx.execute(
                "UPDATE artifacts SET content_security_policy = ?2 WHERE id = ?1",
                params![aid.as_str(), policy],
            )?;
            let mut fields = serde_json::Map::new();
            fields.insert("content_security_policy".into(), policy.into());
            let mut rec =
                AuditRecord::new(AuditKind::ArtifactUpdate, self.now()).with("fields", fields);
            rec.ids.artifact = Some(aid.as_str().to_string());
            self.record_audit(tx, ctx, rec)?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::{DAEMON, store_with_clock};
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn artifact(st: &Store) -> ArtifactId {
        let p = clax_core::publish::validate(
            serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                "title": "Doc",
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap()
        .by(clax_core::attribution::Attribution::Owner);
        let (a, _) = st.create_artifact(DAEMON, p, None).unwrap();
        ArtifactId::parse(&a.id).unwrap()
    }

    #[test]
    fn a_code_is_redeemed_once_on_its_artifact_within_sixty_seconds() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let (a, b) = (artifact(&st), artifact(&st));
        let code = st
            .site_code_mint(&a, &Holder::Owner, None, true, "st")
            .unwrap();
        assert_eq!(code.len(), 43);
        assert!(
            st.site_code_redeem(&code, &b, Some("st"))
                .unwrap()
                .is_none(),
            "B's host"
        );
        // Presented once, on another host, it is gone.
        assert!(
            st.site_code_redeem(&code, &a, Some("st"))
                .unwrap()
                .is_none()
        );
        let code = st
            .site_code_mint(&a, &Holder::Link, None, false, "st")
            .unwrap();
        let (id, holder, partitioned) =
            st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
        assert_eq!((holder, partitioned), (Holder::Link, false));
        assert_eq!(st.site_session(&id, &a).unwrap(), Some(Holder::Link));
        assert_eq!(st.site_session(&id, &b).unwrap(), None);
        // By the ID's SHA-256 alone, as a socket's host keeps it; never by
        // the ID itself.
        let hash = sha256_hex(&id);
        assert_eq!(
            st.site_session_of_hash(&hash, &a).unwrap(),
            Some(Holder::Link)
        );
        assert_eq!(st.site_session_of_hash(&id, &a).unwrap(), None);
        assert_eq!(st.site_session_of_hash(&hash, &b).unwrap(), None);
        assert!(
            st.site_code_redeem(&code, &a, Some("st"))
                .unwrap()
                .is_none(),
            "used"
        );
        let late = st
            .site_code_mint(&a, &Holder::Person("p1".into()), None, false, "st")
            .unwrap();
        clock.advance(SITE_CODE_TTL_SECS);
        assert!(
            st.site_code_redeem(&late, &a, Some("st"))
                .unwrap()
                .is_none(),
            "expired"
        );
    }

    #[test]
    fn a_code_redeems_only_beside_the_state_it_was_minted_for() {
        let (_d, st) = crate::test_util::store();
        let a = artifact(&st);
        for other in [None, Some("another"), Some("")] {
            let code = st
                .site_code_mint(&a, &Holder::Owner, None, false, "st")
                .unwrap();
            assert!(
                st.site_code_redeem(&code, &a, other).unwrap().is_none(),
                "{other:?}"
            );
            assert!(
                st.site_code_redeem(&code, &a, Some("st"))
                    .unwrap()
                    .is_none(),
                "gone once presented"
            );
        }
        let code = st
            .site_code_mint(&a, &Holder::Owner, None, false, "st")
            .unwrap();
        assert!(
            st.site_code_redeem(&code, &a, Some("st"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_session_lasts_an_hour_from_its_last_use() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let a = artifact(&st);
        let code = st
            .site_code_mint(&a, &Holder::Guest("g1".into()), None, false, "st")
            .unwrap();
        let (id, _, _) = st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
        clock.advance(SITE_SESSION_TTL_SECS - 1);
        assert_eq!(
            st.site_session(&id, &a).unwrap(),
            Some(Holder::Guest("g1".into()))
        );
        clock.advance(SITE_SESSION_TTL_SECS - 1);
        assert!(st.site_session(&id, &a).unwrap().is_some(), "renewed");
        clock.advance(SITE_SESSION_TTL_SECS);
        assert!(st.site_session(&id, &a).unwrap().is_none(), "unused");
    }

    #[test]
    fn a_use_soon_after_a_renewal_writes_no_other() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let a = artifact(&st);
        let code = st
            .site_code_mint(&a, &Holder::Guest("g1".into()), None, false, "st")
            .unwrap();
        let (id, _, _) = st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
        // A use inside the renewal interval leaves the expiry where the
        // redemption set it.
        clock.advance(SITE_SESSION_RENEW_SECS - 1);
        assert!(st.site_session(&id, &a).unwrap().is_some());
        clock.advance(SITE_SESSION_TTL_SECS - SITE_SESSION_RENEW_SECS + 1);
        assert!(
            st.site_session(&id, &a).unwrap().is_none(),
            "the early use renewed nothing"
        );
        // A use past the interval renews for the whole lifetime.
        let code = st
            .site_code_mint(&a, &Holder::Guest("g1".into()), None, false, "st")
            .unwrap();
        let (id, _, _) = st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
        clock.advance(SITE_SESSION_RENEW_SECS);
        assert!(st.site_session(&id, &a).unwrap().is_some());
        clock.advance(SITE_SESSION_TTL_SECS - 1);
        assert!(st.site_session(&id, &a).unwrap().is_some(), "renewed");
    }

    #[test]
    fn a_socket_renews_a_live_session_and_never_an_expired_one() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let (a, b) = (artifact(&st), artifact(&st));
        let hash_of = |st: &Store| {
            let code = st
                .site_code_mint(&a, &Holder::Owner, None, false, "st")
                .unwrap();
            let (id, _, _) = st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
            sha256_hex(&id)
        };
        let (renewed, by_b) = (hash_of(&st), hash_of(&st));
        clock.advance(SITE_SESSION_TTL_SECS - 1);
        st.site_session_renew(&renewed, &a).unwrap();
        // Another artifact's host renews nothing.
        st.site_session_renew(&by_b, &b).unwrap();
        clock.advance(SITE_SESSION_TTL_SECS - 1);
        assert_eq!(
            st.site_session_of_hash(&renewed, &a).unwrap(),
            Some(Holder::Owner),
            "renewed"
        );
        assert_eq!(
            st.site_session_of_hash(&by_b, &a).unwrap(),
            None,
            "not by B"
        );
        clock.advance(SITE_SESSION_TTL_SECS);
        st.site_session_renew(&renewed, &a).unwrap();
        assert_eq!(
            st.site_session_of_hash(&renewed, &a).unwrap(),
            None,
            "expired"
        );
    }

    #[test]
    fn a_session_ends_with_its_browser_session() {
        let (_d, st) = crate::test_util::store();
        let a = artifact(&st);
        let signed = st.hosted_setup(DAEMON, "Owner").unwrap();
        let browser = signed.session.sha256_hex();
        let code = st
            .site_code_mint(&a, &Holder::Owner, Some(&browser), true, "st")
            .unwrap();
        let (id, _, _) = st.site_code_redeem(&code, &a, Some("st")).unwrap().unwrap();
        assert_eq!(st.site_session(&id, &a).unwrap(), Some(Holder::Owner));
        let unused = st
            .site_code_mint(&a, &Holder::Owner, Some(&browser), true, "st")
            .unwrap();
        st.end_browser_session(DAEMON, signed.session.expose(), "sign_out")
            .unwrap();
        assert!(st.site_session(&id, &a).unwrap().is_none());
        assert!(
            st.site_code_redeem(&unused, &a, Some("st"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_site_is_private_until_opened_to_the_world() {
        let (_d, st) = crate::test_util::store();
        let a = artifact(&st);
        assert!(!st.site_open_to_world(&a).unwrap());
        st.set_site_open_to_world(&a, true).unwrap();
        assert!(st.site_open_to_world(&a).unwrap());
        st.set_site_open_to_world(&a, false).unwrap();
        assert!(!st.site_open_to_world(&a).unwrap());
    }
}
