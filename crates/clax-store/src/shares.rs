//! One artifact shared with one person (migration 32), and an artifact
//! shared by link listed in the public gallery.
//!
//! - **A share** gives one person [`ShareAccess`] at one artifact. It names
//!   the person by their viewer row, or by a GitHub login
//!   ([`ShareTo::GitHub`]). A login that a GitHub account already signed in
//!   with names that account's person at once; any other waits, and the
//!   account's first sign-in with that login binds it to the person made
//!   then ([`bind_github_shares`]). From then on the share follows the
//!   person, not the login, so a login given up and taken by someone else
//!   does not inherit it.
//! - **Resolution** is [`share_rights`]: the rights every share of a person
//!   holds, which the person's rights take in ([`Store::person_rights`]),
//!   so their browser, their listings and their agents all see them. It is
//!   the one place a person's per-artifact access is resolved.
//! - **General access** is the artifact's [`LinkAccess`] (anyone with the
//!   link), and `link_listed`: an artifact shared by link and listed is
//!   public, shown in [`Store::public_artifacts`].
//!
//! Who may share is the server's rule (the owner, and the artifact's
//! maker); the store records what it is told under the caller's audit
//! context.

use super::Store;
use super::hosted::LinkAccess;
use super::shell_access::Replica;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::rights::Rights;
use clax_core::{CoreError, Result, new_ulid};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};

/// Longest GitHub login, in characters (GitHub's own limit).
pub const MAX_GITHUB_LOGIN: usize = 39;
/// Most shares one artifact holds.
pub const MAX_SHARES_PER_ARTIFACT: usize = 200;
/// Most artifacts [`Store::public_artifacts`] lists.
pub const MAX_PUBLIC_LISTED: usize = 200;

/// What a share lets its person do at its artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareAccess {
    /// [`LinkAccess::Viewer`]'s rights.
    Viewer,
    /// [`LinkAccess::Commenter`]'s rights.
    Commenter,
    /// Read and publish new versions, every comment action (resolving
    /// included), and the page's data at the `interact` level: contents
    /// alone. Never delete, share, change who else has access, or change
    /// the pinned flag or capabilities (the server's admin rule).
    Editor,
}

impl ShareAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            ShareAccess::Viewer => "viewer",
            ShareAccess::Commenter => "commenter",
            ShareAccess::Editor => "editor",
        }
    }

    /// `viewer`, `commenter` or `editor`; anything else is `None`.
    pub fn parse(s: &str) -> Option<ShareAccess> {
        match s {
            "viewer" => Some(ShareAccess::Viewer),
            "commenter" => Some(ShareAccess::Commenter),
            "editor" => Some(ShareAccess::Editor),
            _ => None,
        }
    }

    /// The access objects this access holds at `locations` (artifact IDs).
    fn objects(self, locations: &[String]) -> Vec<Value> {
        let comments: &[&str] = match self {
            ShareAccess::Viewer => &["read", "watch"],
            ShareAccess::Commenter => &["read", "watch", "write", "reply", "send"],
            ShareAccess::Editor => clax_core::rights::COMMENT_ACTIONS,
        };
        let artifacts: &[&str] = match self {
            ShareAccess::Editor => &["read", "update"],
            _ => &["read"],
        };
        let mut out = vec![
            json!({"type": "clax-artifacts", "actions": artifacts, "locations": locations}),
            json!({"type": "clax-comments", "actions": comments, "locations": locations}),
        ];
        if self == ShareAccess::Editor {
            out.push(json!({"type": "clax-db", "actions": ["read", "write"], "level": "interact", "locations": locations}));
        }
        out
    }

    /// The rights this access holds at artifact `aid` alone.
    ///
    /// # Errors
    /// `invalid_rights` when `aid` is not an artifact ID.
    pub fn rights(self, aid: &str) -> Result<Rights> {
        Rights::parse_internal(&Value::Array(self.objects(&[aid.to_string()])))
    }
}

/// Whom a share names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareTo {
    /// A GitHub login, checked and lowercased by [`github_login`].
    GitHub(String),
    /// A person, by public ID.
    Person(String),
}

/// One share, as the sharing dialog lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Share {
    pub id: String,
    pub artifact_id: String,
    pub access: ShareAccess,
    /// The login it was given to (lowercased), if it was given by login.
    pub github_login: Option<String>,
    /// The person's public ID once the share names one; `None` while it
    /// waits for its login's first sign-in.
    pub person: Option<String>,
    /// The person's name, once it names one.
    pub name: Option<String>,
    pub created_at: String,
    /// Who shared it (a public ID).
    pub created_by: Option<String>,
}

/// A share a GitHub login waits on, of a clax whose record moved, now
/// that someone signed in with the login ([`Store::shares_to_bind`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareToBind {
    pub share_id: String,
    pub artifact_id: String,
    /// The viewer row of the person who signed in with the login.
    pub viewer_id: String,
    /// That person's public ID.
    pub person: String,
    /// The access the person holds once bound: the larger of the waiting
    /// share's and the one the person held already.
    pub access: ShareAccess,
}

/// A share a claim moves from one person to another
/// ([`Store::shares_to_fold`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareToFold {
    /// The share as it stands, with the person it leaves.
    pub share: Share,
    /// The public ID of the person it moves to.
    pub into: String,
    /// That person's viewer row.
    pub into_viewer: String,
    /// The access that person holds once it moved.
    pub access: ShareAccess,
}

/// A person the sharing dialog may suggest: their public ID, their name and
/// their GitHub login, if they have one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ShareCandidate {
    pub person: String,
    pub name: Option<String>,
    pub github_login: Option<String>,
}

/// `s` as a GitHub login: an optional leading `@` dropped, then 1 to
/// [`MAX_GITHUB_LOGIN`] ASCII letters, digits and hyphens, not starting with
/// a hyphen; lowercased (GitHub's logins ignore case).
///
/// # Errors
/// `invalid_login` otherwise.
pub fn github_login(s: &str) -> Result<String> {
    let l = s.trim();
    let l = l.strip_prefix('@').unwrap_or(l);
    let ok = !l.is_empty()
        && l.len() <= MAX_GITHUB_LOGIN
        && !l.starts_with('-')
        && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(l.to_ascii_lowercase())
    } else {
        Err(CoreError::invalid(
            "invalid_login",
            "a GitHub login is 1 to 39 letters, digits or hyphens, not starting with a hyphen",
        ))
    }
}

/// The rights every share of viewer row `viewer_id` holds, at live
/// artifacts whose maker is not revoked; `None` when it has none. The one
/// place a person's per-artifact access is resolved.
pub(super) fn share_rights(c: &Connection, viewer_id: &str) -> Result<Option<Rights>> {
    let mut stmt = c.prepare_cached(
        "SELECT s.access, s.artifact_id FROM artifact_shares s
           JOIN artifacts a ON a.id = s.artifact_id AND a.deleted_at IS NULL
           LEFT JOIN viewers m ON m.public_id = a.person
          WHERE s.viewer_id = ?1 AND m.person_revoked_at IS NULL",
    )?;
    let mut by: std::collections::BTreeMap<ShareAccess, Vec<String>> = Default::default();
    for row in stmt.query_map(params![viewer_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (access, aid) = row?;
        if let Some(a) = ShareAccess::parse(&access) {
            by.entry(a).or_default().push(aid);
        }
    }
    if by.is_empty() {
        return Ok(None);
    }
    let objects: Vec<Value> = by.iter().flat_map(|(a, ls)| a.objects(ls)).collect();
    Ok(Some(Rights::parse_internal(&Value::Array(objects))?))
}

/// Binds the shares waiting for GitHub login `login` to viewer row
/// `viewer_id`, at that account's sign-in, as [`give_shares`] does.
/// Returns how many were waiting. A clax whose record moved to its shell
/// object (or is moving) keeps its waiting share: it binds through the
/// shell object ([`Store::shares_to_bind`]).
pub(super) fn bind_github_shares(
    tx: &Transaction<'_>,
    login: &str,
    viewer_id: &str,
) -> Result<usize> {
    let login = login.to_ascii_lowercase();
    let waiting = moving(
        tx,
        "SELECT s.id, s.artifact_id, s.access FROM artifact_shares s
          WHERE s.viewer_id IS NULL AND s.github_login = ?1
            AND NOT EXISTS (SELECT 1 FROM clax_access_moved m WHERE m.artifact_id = s.artifact_id)",
        &login,
    )?;
    let n = waiting.len();
    give_shares(tx, waiting, viewer_id)?;
    Ok(n)
}

/// Moves viewer row `from`'s shares (`from_public` its public ID) to row
/// `into` (`into_public`), as [`give_shares`] does, and makes `into` the
/// creator of the shares `from` made, when a viewer is folded into another.
pub(super) fn fold_shares(
    tx: &Transaction<'_>,
    (from, from_public): (&str, &str),
    (into, into_public): (&str, &str),
) -> Result<()> {
    tx.execute(
        "UPDATE artifact_shares SET created_by = ?2 WHERE created_by = ?1",
        params![from_public, into_public],
    )?;
    let held = moving(
        tx,
        "SELECT id, artifact_id, access FROM artifact_shares WHERE viewer_id = ?1",
        from,
    )?;
    give_shares(tx, held, into)
}

/// A share changing hands: [`bind_github_shares`]'s and [`fold_shares`]'.
struct Moving {
    id: String,
    artifact_id: String,
    access: String,
}

/// The shares `sql` (selecting `id, artifact_id, access`) finds for `arg`.
fn moving(tx: &Transaction<'_>, sql: &str, arg: &str) -> Result<Vec<Moving>> {
    let mut stmt = tx.prepare(sql)?;
    let rows = stmt.query_map(params![arg], |r| {
        Ok(Moving {
            id: r.get(0)?,
            artifact_id: r.get(1)?,
            access: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Gives `shares` to viewer row `viewer_id`. A share of an artifact the
/// person already holds a share of is dropped when it would give less, and
/// replaces it otherwise. The owner's row takes them as anyone's does: the
/// owner reads another person's artifact only through its share.
fn give_shares(tx: &Transaction<'_>, shares: Vec<Moving>, viewer_id: &str) -> Result<()> {
    for m in shares {
        let held: Option<(String, String)> = tx
            .query_row(
                "SELECT id, access FROM artifact_shares WHERE artifact_id = ?1 AND viewer_id = ?2",
                params![m.artifact_id, viewer_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((held_id, held_access)) = held {
            let more = ShareAccess::parse(&m.access) > ShareAccess::parse(&held_access);
            if more {
                tx.execute(
                    "UPDATE artifact_shares SET access = ?2 WHERE id = ?1",
                    params![held_id, m.access],
                )?;
            }
            tx.execute("DELETE FROM artifact_shares WHERE id = ?1", params![m.id])?;
        } else {
            tx.execute(
                "UPDATE artifact_shares SET viewer_id = ?2 WHERE id = ?1",
                params![m.id, viewer_id],
            )?;
        }
    }
    Ok(())
}

const SHARE_SELECT: &str = "SELECT s.id, s.artifact_id, s.access, s.github_login, v.public_id,
        v.display_name, s.created_at, s.created_by
    FROM artifact_shares s LEFT JOIN viewers v ON v.id = s.viewer_id";

fn row_to_share(r: &rusqlite::Row<'_>) -> rusqlite::Result<Share> {
    let access: String = r.get(2)?;
    Ok(Share {
        id: r.get(0)?,
        artifact_id: r.get(1)?,
        access: ShareAccess::parse(&access).unwrap_or(ShareAccess::Viewer),
        github_login: r.get(3)?,
        person: r.get(4)?,
        name: r.get(5)?,
        created_at: r.get(6)?,
        created_by: r.get(7)?,
    })
}

fn live_artifact(tx: &Connection, aid: &str) -> Result<()> {
    let live: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL)",
        params![aid],
        |r| r.get(0),
    )?;
    if live {
        Ok(())
    } else {
        Err(CoreError::NotFound)
    }
}

/// Whom `to` names: the viewer row of a person (an unrevoked person, or
/// the owner) or of the account that last signed in with a GitHub login,
/// and the login when it was given by one.
///
/// # Errors
/// `unknown_person` for a public ID that names no unrevoked person;
/// `invalid_login` for a malformed login.
fn share_subject(tx: &Connection, to: &ShareTo) -> Result<(Option<String>, Option<String>)> {
    Ok(match to {
        ShareTo::Person(pid) => {
            let row: Option<(String, bool, bool, bool)> = tx
                .query_row(
                    "SELECT id, owner, person, person_revoked_at IS NOT NULL
                               FROM viewers WHERE public_id = ?1",
                    params![pid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            match row {
                // The owner reads another person's artifact only
                // through a share, as anyone does (the reach rule).
                Some((id, true, _, _)) | Some((id, false, true, false)) => (Some(id), None),
                _ => {
                    return Err(CoreError::invalid(
                        "unknown_person",
                        "that names no person here",
                    ));
                }
            }
        }
        ShareTo::GitHub(login) => {
            let login = github_login(login)?;
            let known: Option<String> = tx
                .query_row(
                    "SELECT viewer_id FROM github_identities
                              WHERE lower(login) = ?1 ORDER BY signed_in_at DESC LIMIT 1",
                    params![login],
                    |r| r.get(0),
                )
                .optional()?;
            match known {
                Some(id) => (Some(id), Some(login)),
                None => (None, Some(login)),
            }
        }
    })
}

fn audit_share(
    st: &Store,
    tx: &Transaction<'_>,
    ctx: &AuditCtx,
    aid: &str,
    share: Value,
) -> Result<()> {
    let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, st.now())
        .with("fields", json!({ "share": share }));
    rec.ids.artifact = Some(aid.to_string());
    st.record_audit(tx, ctx, rec).map(drop)
}

impl Store {
    /// Artifact `aid`'s shares, oldest first.
    pub fn artifact_shares(&self, aid: &str) -> Result<Vec<Share>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(&format!(
                "{SHARE_SELECT} WHERE s.artifact_id = ?1 ORDER BY s.created_at, s.id"
            ))?;
            Ok(stmt
                .query_map(params![aid], row_to_share)?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Shares artifact `aid` with `to` at `access`, or changes the access of
    /// the share it already has, recording `artifact.update` of its
    /// `share` under `ctx`. `by` is the sharer's public ID. A login a
    /// GitHub account signed in with names that account's person now. The
    /// shell object is not asked: product code shares through
    /// [`Store::share_artifact_answered`] and [`Store::share_artifact_pending`].
    ///
    /// # Errors
    /// `NotFound` for no such live artifact; `unknown_person` for a public
    /// ID that names no unrevoked person (the owner is one to share with:
    /// the owner reads another person's artifact only through its share);
    /// `limit_reached` past
    /// [`MAX_SHARES_PER_ARTIFACT`].
    #[doc(hidden)]
    pub fn share_artifact_for_test(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        to: &ShareTo,
        access: ShareAccess,
        by: Option<&str>,
    ) -> Result<Share> {
        self.share_in(ctx, aid, to, access, by, None)
    }

    /// [`Store::share_artifact_for_test`] for a share with a person the
    /// clax's shell object answered `replica` to, taken in the same
    /// transaction ([`Store::answered`]).
    ///
    /// # Errors
    /// [`Store::share_artifact_for_test`]'s.
    pub fn share_artifact_answered(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        to: &ShareTo,
        access: ShareAccess,
        by: Option<&str>,
        replica: Option<&Replica>,
    ) -> Result<Share> {
        self.share_in(ctx, aid, to, access, by, replica)
    }

    /// [`Store::share_artifact_for_test`] for a login no one signed in with
    /// yet: the instance's alone, as the record holds only shares that name
    /// a person ([`Store::bind_share_answered`] adds it there once someone
    /// signs in with it).
    ///
    /// # Errors
    /// [`Store::share_artifact_for_test`]'s; `invalid_args` for `to` naming
    /// a person.
    pub fn share_artifact_pending(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        to: &ShareTo,
        access: ShareAccess,
        by: Option<&str>,
    ) -> Result<Share> {
        if self.with_read(|c| share_subject(c, to))?.0.is_some() {
            return Err(CoreError::invalid(
                "invalid_args",
                "a share with a person is changed at the clax's shell object",
            ));
        }
        self.share_in(ctx, aid, to, access, by, None)
    }

    fn share_in(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        to: &ShareTo,
        access: ShareAccess,
        by: Option<&str>,
        replica: Option<&Replica>,
    ) -> Result<Share> {
        self.answered(replica, |tx, rows| {
            live_artifact(tx, aid)?;
            let (viewer, login) = share_subject(tx, to)?;
            let existing: Option<String> = match &viewer {
                Some(v) => tx
                    .query_row(
                        "SELECT id FROM artifact_shares WHERE artifact_id = ?1 AND viewer_id = ?2",
                        params![aid, v],
                        |r| r.get(0),
                    )
                    .optional()?,
                None => tx
                    .query_row(
                        "SELECT id FROM artifact_shares
                          WHERE artifact_id = ?1 AND viewer_id IS NULL AND github_login = ?2",
                        params![aid, login],
                        |r| r.get(0),
                    )
                    .optional()?,
            };
            let id = match existing {
                Some(id) if rows => {
                    tx.execute(
                        "UPDATE artifact_shares SET access = ?2,
                                github_login = COALESCE(?3, github_login) WHERE id = ?1",
                        params![id, access.as_str(), login],
                    )?;
                    Some(id)
                }
                Some(id) => Some(id),
                None if rows => {
                    let n: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM artifact_shares WHERE artifact_id = ?1",
                        params![aid],
                        |r| r.get(0),
                    )?;
                    if n as usize >= MAX_SHARES_PER_ARTIFACT {
                        return Err(CoreError::invalid(
                            "limit_reached",
                            format!("an artifact is shared with at most {MAX_SHARES_PER_ARTIFACT} people"),
                        ));
                    }
                    let id = new_ulid();
                    tx.execute(
                        "INSERT INTO artifact_shares (id, artifact_id, viewer_id, github_login, access,
                             created_at, created_by)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![id, aid, viewer, login, access.as_str(), self.now(), by],
                    )?;
                    Some(id)
                }
                None => None,
            };
            // Without its rows (a later change's record holds it), the share
            // as this change made it.
            let share = match id {
                Some(id) => Share {
                    access,
                    ..tx.query_row(
                        &format!("{SHARE_SELECT} WHERE s.id = ?1"),
                        params![id],
                        row_to_share,
                    )?
                },
                None => {
                    let (person, name) = tx.query_row(
                        "SELECT public_id, display_name FROM viewers WHERE id = ?1",
                        params![viewer],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    Share {
                        id: new_ulid(),
                        artifact_id: aid.to_string(),
                        access,
                        github_login: login.clone(),
                        person,
                        name,
                        created_at: self.now(),
                        created_by: by.map(str::to_string),
                    }
                }
            };
            audit_share(
                self,
                tx,
                ctx,
                aid,
                json!({"op": "set", "id": share.id, "person": share.person,
                       "github_login": share.github_login, "access": access.as_str()}),
            )?;
            if rows {
                self.visibility_changed();
            }
            Ok(share)
        })
    }

    /// Removes share `share_id` of artifact `aid`, recording
    /// `artifact.update` of its `share` under `ctx`; returns it. The shell
    /// object is not asked: product code removes a share through
    /// [`Store::unshare_artifact_answered`] and
    /// [`Store::unshare_artifact_pending`].
    ///
    /// # Errors
    /// `NotFound` when the artifact holds no such share.
    #[cfg(test)]
    #[warn(clippy::disallowed_methods)]
    pub fn unshare_artifact(&self, ctx: &AuditCtx, aid: &str, share_id: &str) -> Result<Share> {
        let share = self.share_of(aid, share_id)?;
        self.unshare_in(ctx, aid, &share, None)
    }

    /// Removes `share` (read by [`Store::share_of`]), a share with a person
    /// the clax's shell object answered `replica` to, as
    /// [`Store::unshare_artifact_pending`] does, taken in the same
    /// transaction ([`Store::answered`]); returns it.
    ///
    /// # Errors
    /// The database's.
    pub fn unshare_artifact_answered(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        share: &Share,
        replica: Option<&Replica>,
    ) -> Result<Share> {
        self.unshare_in(ctx, aid, share, replica)
    }

    /// Removes share `share_id` of artifact `aid`, one that waits for its
    /// login's first sign-in (the instance's alone), recording
    /// `artifact.update` of its `share` under `ctx`; returns it.
    ///
    /// # Errors
    /// `NotFound` when the artifact holds no such share; `invalid_args` for
    /// one that names a person.
    pub fn unshare_artifact_pending(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        share_id: &str,
    ) -> Result<Share> {
        let share = self.share_of(aid, share_id)?;
        if share.person.is_some() {
            return Err(CoreError::invalid(
                "invalid_args",
                "a share with a person is changed at the clax's shell object",
            ));
        }
        self.unshare_in(ctx, aid, &share, None)
    }

    fn unshare_in(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        share: &Share,
        replica: Option<&Replica>,
    ) -> Result<Share> {
        self.answered(replica, |tx, rows| {
            if rows {
                let n = tx.execute(
                    "DELETE FROM artifact_shares WHERE id = ?1 AND artifact_id = ?2",
                    params![share.id, aid],
                )?;
                if n == 0 && replica.is_none() {
                    return Err(CoreError::NotFound);
                }
            }
            audit_share(
                self,
                tx,
                ctx,
                aid,
                json!({"op": "remove", "id": share.id, "person": share.person,
                       "github_login": share.github_login}),
            )?;
            if rows {
                self.visibility_changed();
            }
            Ok(share.clone())
        })
    }

    /// Up to `limit` shares a GitHub login waits on, of claxen whose record
    /// moved to their shell object, whose login someone has signed in with
    /// since: each to add at the shell object, then bind
    /// ([`Store::bind_share_answered`]).
    ///
    /// # Errors
    /// The database's.
    pub fn shares_to_bind(&self, limit: usize) -> Result<Vec<ShareToBind>> {
        self.with_read(|c| {
            let mut q = c.prepare(
                "SELECT s.id, s.artifact_id, s.access, v.id, v.public_id, held.access
                   FROM artifact_shares s
                   JOIN clax_access_moved m ON m.artifact_id = s.artifact_id
                   JOIN viewers v ON v.id = (SELECT gi.viewer_id FROM github_identities gi
                                              WHERE lower(gi.login) = s.github_login
                                              ORDER BY gi.signed_in_at DESC LIMIT 1)
                   LEFT JOIN artifact_shares held
                     ON held.artifact_id = s.artifact_id AND held.viewer_id = v.id
                  WHERE s.viewer_id IS NULL AND m.version IS NOT NULL
                  ORDER BY s.id LIMIT ?1",
            )?;
            let rows = q.query_map(params![limit as i64], |r| {
                let waiting: String = r.get(2)?;
                let held: Option<String> = r.get(5)?;
                let access = [Some(waiting), held]
                    .into_iter()
                    .flatten()
                    .filter_map(|a| ShareAccess::parse(&a))
                    .max()
                    .unwrap_or(ShareAccess::Viewer);
                Ok(ShareToBind {
                    share_id: r.get(0)?,
                    artifact_id: r.get(1)?,
                    viewer_id: r.get(3)?,
                    person: r.get(4)?,
                    access,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Binds `bind` (from [`Store::shares_to_bind`]), the share the clax's
    /// shell object answered `replica` to, as a sign-in binds one
    /// ([`give_shares`]), taken in the same transaction
    /// ([`Store::answered`]). Without its rows the waiting share goes: the
    /// record taken holds the person's. Changes nothing for one bound
    /// already.
    ///
    /// # Errors
    /// The database's.
    pub fn bind_share_answered(&self, bind: &ShareToBind, replica: Option<&Replica>) -> Result<()> {
        self.answered(replica, |tx, rows| {
            let waiting: Option<String> = tx
                .query_row(
                    "SELECT access FROM artifact_shares WHERE id = ?1 AND viewer_id IS NULL",
                    params![bind.share_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(access) = waiting else {
                return Ok(());
            };
            if rows {
                let m = Moving {
                    id: bind.share_id.clone(),
                    artifact_id: bind.artifact_id.clone(),
                    access,
                };
                give_shares(tx, vec![m], &bind.viewer_id)?;
                self.visibility_changed();
            } else {
                tx.execute(
                    "DELETE FROM artifact_shares WHERE id = ?1",
                    params![bind.share_id],
                )?;
            }
            Ok(())
        })
    }

    /// The shares a claim of `cookie` for the owner
    /// ([`Store::claim_for_owner`]) would move from one person to another,
    /// of claxen whose record moved to their shell object: each to make
    /// there first, the share with the person it moves to (at the larger
    /// access of the two) and then without the one it leaves.
    ///
    /// # Errors
    /// The database's.
    pub fn shares_to_fold(&self, cookie: &str) -> Result<Vec<ShareToFold>> {
        self.with_read(|c| {
            let Some((from, into)) = super::viewers::claim_pair(self, c, cookie)? else {
                return Ok(Vec::new());
            };
            let mut q = c.prepare(&format!(
                "{SHARE_SELECT}
                   JOIN clax_access_moved m ON m.artifact_id = s.artifact_id
                  WHERE s.viewer_id = ?1 AND m.version IS NOT NULL ORDER BY s.id"
            ))?;
            let shares: Vec<Share> = q
                .query_map(params![from.id], row_to_share)?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::new();
            for share in shares {
                let held: Option<String> = c
                    .query_row(
                        "SELECT access FROM artifact_shares WHERE artifact_id = ?1 AND viewer_id = ?2",
                        params![share.artifact_id, into.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let access = held
                    .as_deref()
                    .and_then(ShareAccess::parse)
                    .map_or(share.access, |h| h.max(share.access));
                out.push(ShareToFold {
                    into: into.public_id.clone(),
                    into_viewer: into.id.clone(),
                    access,
                    share,
                });
            }
            Ok(out)
        })
    }

    /// One step of moving `fold` (from [`Store::shares_to_fold`]) that the
    /// clax's shell object answered `replica` to, taken in the same
    /// transaction ([`Store::answered`]): the share with the person it
    /// moves to (`into`), or the one it leaves gone. The claim records the
    /// move (`viewer.claim`), so neither records its own.
    ///
    /// # Errors
    /// The database's.
    pub fn fold_share_answered(
        &self,
        fold: &ShareToFold,
        into: bool,
        replica: Option<&Replica>,
    ) -> Result<()> {
        self.answered(replica, |tx, rows| {
            if !rows {
                return Ok(());
            }
            let aid = &fold.share.artifact_id;
            if into {
                let n = tx.execute(
                    "UPDATE artifact_shares SET access = ?3 WHERE artifact_id = ?1 AND viewer_id = ?2",
                    params![aid, fold.into_viewer, fold.access.as_str()],
                )?;
                if n == 0 {
                    tx.execute(
                        "INSERT INTO artifact_shares (id, artifact_id, viewer_id, access, created_at, created_by)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![new_ulid(), aid, fold.into_viewer, fold.access.as_str(),
                                fold.share.created_at, fold.share.created_by],
                    )?;
                }
            } else {
                tx.execute("DELETE FROM artifact_shares WHERE id = ?1", params![fold.share.id])?;
            }
            self.visibility_changed();
            Ok(())
        })
    }

    /// Share `share_id` of artifact `aid`.
    ///
    /// # Errors
    /// `NotFound` when the artifact holds no such share.
    pub fn share_of(&self, aid: &str, share_id: &str) -> Result<Share> {
        self.with_read(|c| {
            c.query_row(
                &format!("{SHARE_SELECT} WHERE s.id = ?1 AND s.artifact_id = ?2"),
                params![share_id, aid],
                row_to_share,
            )
            .optional()?
            .ok_or(CoreError::NotFound)
        })
    }

    /// The person (by public ID) a share of artifact `aid` with `to` would
    /// name, checked as [`Store::share_artifact`] checks it, before the
    /// clax's shell object is asked: `None` for a login no one signed in
    /// with yet, whose share the record holds only once it names someone.
    ///
    /// # Errors
    /// [`Store::share_artifact`]'s.
    pub fn share_person(&self, aid: &str, to: &ShareTo) -> Result<Option<String>> {
        self.with_read(|c| {
            live_artifact(c, aid)?;
            let (viewer, _) = share_subject(c, to)?;
            let Some(viewer) = viewer else {
                return Ok(None);
            };
            let (shared, n): (bool, i64) = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifact_shares WHERE artifact_id = ?1 AND viewer_id = ?2),
                        (SELECT COUNT(*) FROM artifact_shares WHERE artifact_id = ?1)",
                params![aid, viewer],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if !shared && n as usize >= MAX_SHARES_PER_ARTIFACT {
                return Err(CoreError::invalid(
                    "limit_reached",
                    format!("an artifact is shared with at most {MAX_SHARES_PER_ARTIFACT} people"),
                ));
            }
            Ok(c.query_row(
                "SELECT public_id FROM viewers WHERE id = ?1",
                params![viewer],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether artifact `aid` will be listed once [`Store::set_general_access`]
    /// sets `access` and `listed` (`None` keeps it), checked as it checks
    /// them, before the clax's shell object is asked.
    ///
    /// # Errors
    /// [`Store::set_general_access`]'s.
    pub fn general_access_listed(
        &self,
        aid: &str,
        access: Option<LinkAccess>,
        listed: Option<bool>,
    ) -> Result<bool> {
        if access.is_none() && listed == Some(true) {
            return Err(CoreError::invalid(
                "invalid_args",
                "only an artifact shared by link is listed in public",
            ));
        }
        let held: bool = self.with_read(|c| {
            c.query_row(
                "SELECT link_listed FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                params![aid],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(CoreError::NotFound)
        })?;
        Ok(access.is_some() && listed.unwrap_or(held))
    }

    /// Whether artifact `aid` is listed in the public gallery: shared by
    /// link, live and listed.
    pub fn link_listed(&self, aid: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NULL
                                 AND link_access IS NOT NULL AND link_listed = 1)",
                params![aid],
                |r| r.get(0),
            )?)
        })
    }

    /// Sets artifact `aid`'s general access: shared by link with `access`
    /// (`None`: not, which also unlists it), and, when `listed` is given,
    /// whether it is listed in the public gallery (`None` keeps it).
    /// Records `artifact.update` of its `link_access` and `link_listed`
    /// under `ctx`. Returns the access and listing now held. The shell
    /// object is not asked: product code sets it through
    /// [`Store::set_general_access_answered`].
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist; `invalid_args` for
    /// listing an artifact not shared by link.
    #[doc(hidden)]
    pub fn set_general_access_for_test(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        access: Option<LinkAccess>,
        listed: Option<bool>,
    ) -> Result<(Option<LinkAccess>, bool)> {
        self.set_general_access_answered(ctx, aid, access, listed, None)
    }

    /// [`Store::set_general_access_for_test`], with the record of the
    /// clax's shell object answered, taken in the same transaction
    /// ([`Store::answered`]).
    ///
    /// # Errors
    /// [`Store::set_general_access_for_test`]'s.
    pub fn set_general_access_answered(
        &self,
        ctx: &AuditCtx,
        aid: &str,
        access: Option<LinkAccess>,
        listed: Option<bool>,
        replica: Option<&Replica>,
    ) -> Result<(Option<LinkAccess>, bool)> {
        if access.is_none() && listed == Some(true) {
            return Err(CoreError::invalid(
                "invalid_args",
                "only an artifact shared by link is listed in public",
            ));
        }
        self.answered(replica, |tx, rows| {
            let value = access.map(LinkAccess::as_str);
            let held: bool = tx
                .query_row(
                    "SELECT link_listed FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                    params![aid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(CoreError::NotFound)?;
            let now_listed = access.is_some() && listed.unwrap_or(held);
            if rows {
                tx.execute(
                    "UPDATE artifacts SET link_access = ?2, link_listed = ?3 WHERE id = ?1",
                    params![aid, value, now_listed],
                )?;
            }
            let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, self.now()).with(
                "fields",
                json!({ "link_access": value, "link_listed": now_listed }),
            );
            rec.ids.artifact = Some(aid.to_string());
            self.record_audit(tx, ctx, rec)?;
            Ok((access, now_listed))
        })
    }

    /// The public gallery: live artifacts shared by link and listed, except
    /// a revoked person's, as `(ID, title)`, most recently updated first, at
    /// most [`MAX_PUBLIC_LISTED`].
    pub fn public_artifacts(&self) -> Result<Vec<(String, String)>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT a.id, a.title FROM artifacts a
                   LEFT JOIN viewers m ON m.public_id = a.person
                  WHERE a.link_listed = 1 AND a.link_access IS NOT NULL
                    AND a.deleted_at IS NULL AND m.person_revoked_at IS NULL
                  ORDER BY a.updated_at DESC, a.id LIMIT ?1",
            )?;
            Ok(stmt
                .query_map(params![MAX_PUBLIC_LISTED as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Every unrevoked person who is not the owner, with their GitHub
    /// login when they have one, by name: whom the owner's sharing dialog
    /// suggests.
    pub fn share_candidates(&self) -> Result<Vec<ShareCandidate>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT v.public_id, v.display_name, gi.login FROM viewers v
                   LEFT JOIN github_identities gi ON gi.viewer_id = v.id
                  WHERE v.person = 1 AND v.owner = 0 AND v.person_revoked_at IS NULL
                    AND gi.blocked_at IS NULL
                  ORDER BY lower(COALESCE(v.display_name, gi.login, '')), v.public_id",
            )?;
            Ok(stmt
                .query_map([], |r| {
                    Ok(ShareCandidate {
                        person: r.get(0)?,
                        name: r.get(1)?,
                        github_login: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::github::GitHubUser;
    use crate::people::InvitePerson;
    use crate::test_util::{DAEMON, artifact, store};
    use clax_core::rights::RightType;

    fn code_of<T: std::fmt::Debug>(r: Result<T>) -> String {
        match r {
            Err(CoreError::Invalid { code, .. }) => code.to_string(),
            Err(CoreError::NotFound) => "not_found".into(),
            other => format!("{other:?}"),
        }
    }

    fn gh(id: i64, login: &str) -> GitHubUser {
        GitHubUser {
            id,
            login: login.into(),
            name: None,
            avatar_url: None,
        }
    }

    /// A hosted store with its owner, and a GitHub member, Sam.
    fn hosted() -> (tempfile::TempDir, Store, String) {
        let (d, st) = store();
        st.hosted_setup(DAEMON, "Ada").unwrap();
        let (signed, _) = st.github_sign_in(DAEMON, &gh(7, "sam-lee"), false).unwrap();
        (d, st, signed.who.viewer.public_id)
    }

    fn may(st: &Store, pid: &str, kind: RightType, action: &str, aid: &str) -> bool {
        let own = |x: &str| st.artifact_created_by(x, Some(pid)).unwrap_or(false);
        st.person_rights(pid)
            .unwrap()
            .allows(kind, action, Some(aid), &own)
    }

    #[test]
    fn each_access_holds_its_rights_at_its_artifact_alone() {
        let (_d, st, sam) = hosted();
        let (a, other) = (artifact(&st, None), artifact(&st, None));
        let (a, other) = (a.as_str(), other.as_str());
        let r = |k, act| may(&st, &sam, k, act, a);
        assert!(!r(RightType::Artifacts, "read"), "nothing before a share");
        let to = ShareTo::Person(sam.clone());
        st.share_artifact_for_test(DAEMON, a, &to, ShareAccess::Viewer, None)
            .unwrap();
        assert!(r(RightType::Artifacts, "read"));
        assert!(r(RightType::Comments, "read"));
        assert!(
            !r(RightType::Comments, "write"),
            "a viewer does not comment"
        );
        assert!(!r(RightType::Artifacts, "update"));
        st.share_artifact_for_test(DAEMON, a, &to, ShareAccess::Commenter, None)
            .unwrap();
        assert!(r(RightType::Comments, "write") && r(RightType::Comments, "reply"));
        assert!(
            !r(RightType::Comments, "resolve"),
            "a commenter does not resolve"
        );
        assert!(
            !r(RightType::Artifacts, "update"),
            "a commenter does not publish"
        );
        assert!(!r(RightType::Db, "write"));
        st.share_artifact_for_test(DAEMON, a, &to, ShareAccess::Editor, None)
            .unwrap();
        assert!(r(RightType::Artifacts, "update"), "an editor publishes");
        assert!(r(RightType::Comments, "resolve"));
        assert!(
            !r(RightType::Artifacts, "delete"),
            "an editor does not delete"
        );
        let own = |_: &str| false;
        let rights = st.person_rights(&sam).unwrap();
        assert_eq!(
            rights.db_level(a, "write", &own),
            Some(clax_core::db::Level::Interact)
        );
        assert!(!may(&st, &sam, RightType::Artifacts, "read", other));
        assert_eq!(
            st.artifact_shares(a).unwrap().len(),
            1,
            "one share, changed"
        );
        // People shows the rights set on the person, not their shares.
        let row = st
            .people()
            .unwrap()
            .into_iter()
            .find(|p| p.viewer.public_id == sam);
        assert_eq!(row.unwrap().rights, crate::github::member_rights());
        let s = st.artifact_shares(a).unwrap().remove(0);
        st.unshare_artifact(DAEMON, a, &s.id).unwrap();
        assert!(
            !r(RightType::Artifacts, "read"),
            "removed, it holds nothing"
        );
        assert_eq!(code_of(st.unshare_artifact(DAEMON, a, &s.id)), "not_found");
    }

    #[test]
    fn a_login_share_waits_for_its_first_sign_in_then_follows_the_person() {
        let (_d, st, _sam) = hosted();
        let a = artifact(&st, None);
        let a = a.as_str();
        let s = st
            .share_artifact_for_test(
                DAEMON,
                a,
                &ShareTo::GitHub("@Octo-Cat".into()),
                ShareAccess::Commenter,
                Some("u_x"),
            )
            .unwrap();
        assert_eq!(s.github_login.as_deref(), Some("octo-cat"));
        assert_eq!(
            (s.person.as_deref(), s.created_by.as_deref()),
            (None, Some("u_x"))
        );
        let (signed, _) = st
            .github_sign_in(DAEMON, &gh(42, "octo-cat"), false)
            .unwrap();
        let octo = signed.who.viewer.public_id;
        assert!(may(&st, &octo, RightType::Comments, "write", a));
        let s = st.artifact_shares(a).unwrap().remove(0);
        assert_eq!(s.person.as_deref(), Some(octo.as_str()));
        // A login already signed in names its person at once; the same
        // person again changes the one share.
        let b = artifact(&st, None);
        let b = b.as_str();
        st.share_artifact_for_test(
            DAEMON,
            b,
            &ShareTo::GitHub("octo-cat".into()),
            ShareAccess::Viewer,
            None,
        )
        .unwrap();
        st.share_artifact_for_test(
            DAEMON,
            b,
            &ShareTo::Person(octo.clone()),
            ShareAccess::Editor,
            None,
        )
        .unwrap();
        assert_eq!(st.artifact_shares(b).unwrap().len(), 1);
        assert!(may(&st, &octo, RightType::Artifacts, "update", b));
        // The account renames; someone else takes the login and signs up:
        // they inherit nothing.
        st.github_sign_in(DAEMON, &gh(42, "octo-renamed"), false)
            .unwrap();
        let (other, _) = st
            .github_sign_in(DAEMON, &gh(99, "octo-cat"), false)
            .unwrap();
        let other = other.who.viewer.public_id;
        assert!(!may(&st, &other, RightType::Artifacts, "read", a));
        assert!(!may(&st, &other, RightType::Artifacts, "read", b));
        assert!(may(&st, &octo, RightType::Artifacts, "read", a));
    }

    #[test]
    fn a_login_share_waiting_for_the_owners_account_binds_to_the_owner_at_sign_in() {
        let (_d, st, _sam) = hosted();
        let a = artifact(&st, None);
        let a = a.as_str();
        let s = st
            .share_artifact_for_test(
                DAEMON,
                a,
                &ShareTo::GitHub("ada-gh".into()),
                ShareAccess::Editor,
                None,
            )
            .unwrap();
        assert_eq!(s.person, None, "the login is linked to no one yet");
        st.github_sign_in(DAEMON, &gh(1, "ada-gh"), true).unwrap();
        let owner = st.owner().unwrap().unwrap().public_id;
        let shares = st.artifact_shares(a).unwrap();
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].person.as_deref(), Some(owner.as_str()));
        // A later share by the login names the owner at once, at its access.
        let again = st
            .share_artifact_for_test(
                DAEMON,
                a,
                &ShareTo::GitHub("ada-gh".into()),
                ShareAccess::Viewer,
                None,
            )
            .unwrap();
        assert_eq!(again.person.as_deref(), Some(owner.as_str()));
        assert_eq!(st.artifact_shares(a).unwrap().len(), 1);
    }

    #[test]
    fn a_pending_share_and_a_persons_share_merge_at_sign_in_keeping_the_more() {
        let (_d, st, _sam) = hosted();
        let a = artifact(&st, None);
        let a = a.as_str();
        let (_, code) = st
            .create_invite(DAEMON, InvitePerson::New("Mia".into()), None)
            .unwrap();
        let mia = st
            .redeem_invite_in_browser(DAEMON, code.expose())
            .unwrap()
            .who
            .viewer;
        st.share_artifact_for_test(
            DAEMON,
            a,
            &ShareTo::Person(mia.public_id.clone()),
            ShareAccess::Viewer,
            None,
        )
        .unwrap();
        st.share_artifact_for_test(
            DAEMON,
            a,
            &ShareTo::GitHub("mia".into()),
            ShareAccess::Editor,
            None,
        )
        .unwrap();
        assert_eq!(st.artifact_shares(a).unwrap().len(), 2);
        st.with_tx(|tx| bind_github_shares(tx, "Mia", &mia.id))
            .unwrap();
        let shares = st.artifact_shares(a).unwrap();
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].access, ShareAccess::Editor);
    }

    #[test]
    fn shares_take_the_owner_and_refuse_strangers_bad_logins_and_dead_artifacts() {
        let (_d, st, sam) = hosted();
        let a = artifact(&st, None);
        let a = a.as_str();
        let owner = st.owner().unwrap().unwrap().public_id;
        let share =
            |to: ShareTo| st.share_artifact_for_test(DAEMON, a, &to, ShareAccess::Viewer, None);
        assert_eq!(
            share(ShareTo::Person(owner.clone())).unwrap().person,
            Some(owner)
        );
        assert_eq!(
            code_of(share(ShareTo::Person("u_nobody".into()))),
            "unknown_person"
        );
        for bad in ["", "@", "-lead", "has space", "a_b", "é", &"x".repeat(40)] {
            assert_eq!(
                code_of(share(ShareTo::GitHub(bad.into()))),
                "invalid_login",
                "{bad}"
            );
        }
        assert_eq!(github_login(&"x".repeat(39)).unwrap().len(), 39);
        assert_eq!(
            code_of(st.share_artifact_for_test(
                DAEMON,
                "7q3k9mzx2b4t",
                &ShareTo::Person(sam.clone()),
                ShareAccess::Viewer,
                None
            )),
            "not_found"
        );
        st.share_artifact_for_test(
            DAEMON,
            a,
            &ShareTo::Person(sam.clone()),
            ShareAccess::Editor,
            None,
        )
        .unwrap();
        st.with_tx(|tx| {
            tx.execute(
                "UPDATE artifacts SET deleted_at = 'x' WHERE id = ?1",
                params![a],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            !may(&st, &sam, RightType::Artifacts, "read", a),
            "a deleted artifact's share holds nothing"
        );
    }

    #[test]
    fn an_agent_token_of_the_person_holds_their_shares() {
        let (_d, st, sam) = hosted();
        let a = artifact(&st, None);
        let sam_row = st.viewer_by_public_id(&sam).unwrap().unwrap();
        let (t, _) = st
            .mint_agent_token(DAEMON, &sam_row.id, "laptop", "203.0.113.9")
            .unwrap();
        let none = |_: &str| false;
        let reads = || {
            st.grant_caller(&t.id, None).unwrap().rights.allows(
                RightType::Artifacts,
                "update",
                Some(a.as_str()),
                &none,
            )
        };
        assert!(!reads());
        st.share_artifact_for_test(
            DAEMON,
            a.as_str(),
            &ShareTo::Person(sam.clone()),
            ShareAccess::Editor,
            None,
        )
        .unwrap();
        assert!(reads(), "the share reaches the person's agents");
    }

    #[test]
    fn the_public_gallery_lists_only_listed_pages_shared_by_link() {
        let (_d, st, _sam) = hosted();
        let (a, b, c) = (
            artifact(&st, None),
            artifact(&st, None),
            artifact(&st, None),
        );
        let (a, b, c) = (a.as_str(), b.as_str(), c.as_str());
        assert_eq!(
            code_of(st.set_general_access_for_test(DAEMON, a, None, Some(true))),
            "invalid_args"
        );
        assert_eq!(
            st.set_general_access_for_test(DAEMON, a, Some(LinkAccess::Viewer), Some(true))
                .unwrap(),
            (Some(LinkAccess::Viewer), true)
        );
        st.set_general_access_for_test(DAEMON, b, Some(LinkAccess::Commenter), None)
            .unwrap();
        st.share_artifact_for_test(
            DAEMON,
            c,
            &ShareTo::GitHub("someone".into()),
            ShareAccess::Editor,
            None,
        )
        .unwrap();
        let ids = |st: &Store| {
            st.public_artifacts()
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&st), vec![a.to_string()]);
        assert!(st.link_listed(a).unwrap() && !st.link_listed(b).unwrap());
        // Changing the link's access keeps the listing; stopping unlists.
        assert_eq!(
            st.set_general_access_for_test(DAEMON, a, Some(LinkAccess::Commenter), None)
                .unwrap(),
            (Some(LinkAccess::Commenter), true)
        );
        st.set_general_access_for_test(DAEMON, a, None, None)
            .unwrap();
        assert!(ids(&st).is_empty());
        st.set_general_access_for_test(DAEMON, a, Some(LinkAccess::Viewer), None)
            .unwrap();
        assert!(ids(&st).is_empty(), "sharing by link again does not relist");
        // Stopping through the older link setter unlists too.
        st.set_general_access_for_test(DAEMON, b, Some(LinkAccess::Viewer), Some(true))
            .unwrap();
        st.set_link_access_for_test(DAEMON, b, None).unwrap();
        assert!(!st.link_listed(b).unwrap());
        st.set_link_access_for_test(DAEMON, b, Some(LinkAccess::Viewer))
            .unwrap();
        assert!(
            ids(&st).is_empty(),
            "a link stopped then given again is not listed"
        );
    }
}
