//! What a clax's site holds of its own access and policy: who it was
//! opened for ([`Holder`], as the instance records admissions to a clax's
//! own store, `crate::clax_admissions`), whether it is open to the world
//! (`artifacts.site_access`), and the `Content-Security-Policy` its pages
//! are served with.

use super::Store;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::{ArtifactId, Result};
use rusqlite::{OptionalExtension, params};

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

/// Who a clax's own store was admitted for ([`crate::clax_admissions`]).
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

impl Store {
    /// Whether artifact `aid`'s site is open to the world
    /// (`artifacts.site_access` is `world`); false for one that does not
    /// exist, and while its maker is revoked (their pages are taken down
    /// until they are reinstated, `crate::reach`)
    /// ([`crate::access::ClaxAccess::open_to_world`]).
    ///
    /// # Errors
    /// The database's.
    pub fn site_open_to_world(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(crate::access::record_in(c, aid.as_str())?.is_some_and(|r| r.open_to_world()))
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

    /// Opens artifact `aid`'s site to the world (`world`) or closes it. The
    /// shell object is not asked: product code opens it through
    /// [`Store::set_site_open_to_world_answered`].
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist; the database's.
    #[doc(hidden)]
    pub fn set_site_open_to_world_for_test(&self, aid: &ArtifactId, world: bool) -> Result<()> {
        self.set_site_open_to_world_answered(aid, world, None)
    }

    /// [`Store::set_site_open_to_world_for_test`], with the record of the
    /// clax's shell object answered (`crate::access_replica`), taken in the
    /// same transaction ([`Store::answered`]).
    ///
    /// # Errors
    /// [`Store::set_site_open_to_world_for_test`]'s.
    pub fn set_site_open_to_world_answered(
        &self,
        aid: &ArtifactId,
        world: bool,
        replica: Option<&crate::shell_access::Replica>,
    ) -> Result<()> {
        let access = if world { "world" } else { "private" };
        self.answered(replica, |tx, rows| {
            let n = if rows {
                tx.execute(
                    "UPDATE artifacts SET site_access = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                    params![aid.as_str(), access],
                )?
            } else {
                tx.query_row(
                    "SELECT COUNT(*) FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                    params![aid.as_str()],
                    |r| r.get(0),
                )?
            };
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
        self.with_read(|c| {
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
    use crate::test_util::DAEMON;

    fn artifact(st: &Store) -> ArtifactId {
        let p = clax_core::publish::validate(
            serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                "title": "Doc",
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap();
        let (a, _) = st.create_artifact(DAEMON, p, None).unwrap();
        ArtifactId::parse(&a.id).unwrap()
    }

    #[test]
    fn a_site_is_private_until_opened_to_the_world() {
        let (_d, st) = crate::test_util::store();
        let a = artifact(&st);
        assert!(!st.site_open_to_world(&a).unwrap());
        st.set_site_open_to_world_for_test(&a, true).unwrap();
        assert!(st.site_open_to_world(&a).unwrap());
        st.set_site_open_to_world_for_test(&a, false).unwrap();
        assert!(!st.site_open_to_world(&a).unwrap());
    }
}
