//! Shared Spaces (migration 72): named collections of members and artifacts.
//!
//! Placing an artifact in a space shares it with every unrevoked member of
//! the space (and their agents) at that member's space role (`viewer`,
//! `commenter`, `editor`, or `admin`) with zero duplicated rows in
//! `artifact_shares`. Effective access per artifact is resolved dynamically by
//! [`super::shares::share_rights`] as `MAX(direct share, space roles)`.
//!
//! As in `queue_members`, the owner is stored in `space_members.person_id`
//! under [`OWNER_MEMBER`] (`*owner`) so local daemons work even before the
//! owner has a `viewers` row; `created_by` and `added_by` use `NULL` for the
//! owner and `Some(public_id)` for a connected person.

use super::Store;
use super::shares::{ShareAccess, github_login};
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::spaces::{
    MAX_ARTIFACTS_PER_SPACE, MAX_MEMBERS_PER_SPACE, MAX_SPACES, Space, SpaceMember, SpaceSummary,
    check_description, check_name, new_id,
};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

/// Key stored in `space_members.person_id` for the owner.
pub const OWNER_MEMBER: &str = clax_core::visibility::OWNER;

/// Maps an actor's `person` (`None` for the owner) to `space_members.person_id`.
pub fn member_key(person: Option<&str>) -> &str {
    person.unwrap_or(OWNER_MEMBER)
}

/// Whom a space membership mutation names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpaceTarget {
    /// The instance owner.
    Owner,
    /// A person by public ID (or `"owner"` / `"*owner"`).
    Person(String),
    /// A signed-in person by GitHub login.
    GitHub(String),
}

fn row_to_space(r: &rusqlite::Row<'_>) -> rusqlite::Result<Space> {
    Ok(Space {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        created_by: r.get(3)?,
        created_at: r.get(4)?,
        updated_at: r.get(5)?,
    })
}

fn row_to_member(r: &rusqlite::Row<'_>) -> rusqlite::Result<SpaceMember> {
    let raw_key: String = r.get(0)?;
    let is_owner = raw_key == OWNER_MEMBER;
    let viewer_public_id: Option<String> = r.get(4)?;
    let person_id = if is_owner {
        viewer_public_id.unwrap_or_else(|| "owner".to_string())
    } else {
        raw_key
    };
    Ok(SpaceMember {
        person_id,
        is_owner,
        display_name: r.get(5)?,
        github_login: r.get(6)?,
        access: r.get(1)?,
        added_by: r.get(2)?,
        created_at: r.get(3)?,
    })
}

const MEMBER_SELECT: &str = "SELECT sm.person_id, sm.access, sm.added_by, sm.created_at,
        v.public_id, v.display_name,
        (SELECT gi.login FROM github_identities gi
          WHERE gi.viewer_id = v.id AND gi.blocked_at IS NULL
          ORDER BY gi.signed_in_at DESC LIMIT 1)
   FROM space_members sm
   LEFT JOIN viewers v ON (
     (sm.person_id = '*owner' AND v.owner = 1)
     OR (sm.person_id <> '*owner' AND v.public_id = sm.person_id)
   )";

fn active_admin_count(tx: &Connection, sid: &str) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT COUNT(*) FROM space_members sm
           LEFT JOIN viewers v ON v.public_id = sm.person_id
          WHERE sm.space_id = ?1
            AND sm.access = 'admin'
            AND (sm.person_id = '*owner' OR (v.person = 1 AND v.person_revoked_at IS NULL))",
        params![sid],
        |r| r.get(0),
    )?)
}

fn space_exists(tx: &Connection, sid: &str) -> Result<()> {
    let ok: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = ?1)",
        params![sid],
        |r| r.get(0),
    )?;
    if ok { Ok(()) } else { Err(CoreError::NotFound) }
}

fn space_artifact_ids_in(c: &Connection, sid: &str) -> Result<Vec<String>> {
    let mut stmt = c.prepare(
        "SELECT sa.artifact_id
           FROM space_artifacts sa
           JOIN artifacts a ON a.id = sa.artifact_id AND a.deleted_at IS NULL
           LEFT JOIN viewers m ON m.public_id = a.person
          WHERE sa.space_id = ?1 AND m.person_revoked_at IS NULL
          ORDER BY a.updated_at DESC, a.id",
    )?;
    Ok(stmt
        .query_map(params![sid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn resolve_member_key_in(c: &Connection, pid: &str) -> Result<String> {
    if pid == "owner" || pid == OWNER_MEMBER {
        return Ok(OWNER_MEMBER.to_string());
    }
    let is_owner: Option<bool> = c
        .query_row(
            "SELECT owner FROM viewers WHERE public_id = ?1",
            params![pid],
            |r| r.get(0),
        )
        .optional()?;
    if is_owner == Some(true) {
        return Ok(OWNER_MEMBER.to_string());
    }
    Ok(pid.to_string())
}

fn resolve_target_in(tx: &Connection, target: &SpaceTarget) -> Result<String> {
    match target {
        SpaceTarget::Owner => Ok(OWNER_MEMBER.to_string()),
        SpaceTarget::Person(pid) => {
            if pid == "owner" || pid == OWNER_MEMBER {
                return Ok(OWNER_MEMBER.to_string());
            }
            let row: Option<(bool, bool, bool)> = tx
                .query_row(
                    "SELECT owner, person, person_revoked_at IS NOT NULL
                       FROM viewers WHERE public_id = ?1",
                    params![pid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match row {
                Some((true, _, _)) => Ok(OWNER_MEMBER.to_string()),
                Some((false, true, false)) => Ok(pid.clone()),
                _ => Err(CoreError::invalid(
                    "unknown_person",
                    "that names no person here",
                )),
            }
        }
        SpaceTarget::GitHub(raw) => {
            let login = github_login(raw)?;
            let row: Option<(String, bool, bool, bool)> = tx
                .query_row(
                    "SELECT v.public_id, v.owner, v.person, v.person_revoked_at IS NOT NULL
                       FROM github_identities gi
                       JOIN viewers v ON v.id = gi.viewer_id
                      WHERE lower(gi.login) = ?1 AND gi.blocked_at IS NULL
                      ORDER BY gi.signed_in_at DESC LIMIT 1",
                    params![login],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            match row {
                Some((_, true, _, _)) => Ok(OWNER_MEMBER.to_string()),
                Some((pub_id, false, true, false)) => Ok(pub_id),
                _ => Err(CoreError::invalid(
                    "unknown_person",
                    "no signed-in person here has that GitHub login",
                )),
            }
        }
    }
}

/// Adds artifact `aid` to space `sid` inside an open transaction (used both by
/// [`Store::add_space_artifact`] and atomic creation into a space). Returns
/// `true` when newly inserted, `false` when already present.
pub(crate) fn add_space_artifact_in(
    st: &Store,
    tx: &Transaction<'_>,
    ctx: &AuditCtx,
    sid: &str,
    aid: &str,
    added_by: Option<&str>,
) -> Result<bool> {
    space_exists(tx, sid)?;
    let row: Option<(String, bool, bool)> = tx
        .query_row(
            "SELECT kind, hidden, remote_mirror FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
            params![aid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((kind, hidden, remote_mirror)) = row else {
        return Err(CoreError::NotFound);
    };
    if kind == "live" || hidden || remote_mirror {
        return Err(CoreError::invalid(
            "invalid_artifact",
            "only regular artifacts can be added to a space",
        ));
    }
    let already: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM space_artifacts WHERE space_id = ?1 AND artifact_id = ?2)",
        params![sid, aid],
        |r| r.get(0),
    )?;
    if already {
        return Ok(false);
    }
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM space_artifacts sa
           JOIN artifacts a ON a.id = sa.artifact_id AND a.deleted_at IS NULL
          WHERE sa.space_id = ?1",
        params![sid],
        |r| r.get(0),
    )?;
    if count as usize >= MAX_ARTIFACTS_PER_SPACE {
        return Err(CoreError::invalid(
            "limit_reached",
            format!("a space holds at most {MAX_ARTIFACTS_PER_SPACE} artifacts"),
        ));
    }
    let now = st.now();
    tx.execute(
        "INSERT INTO space_artifacts (space_id, artifact_id, added_by, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![sid, aid, added_by, now],
    )?;
    tx.execute(
        "UPDATE spaces SET updated_at = ?2 WHERE id = ?1",
        params![sid, now],
    )?;
    let mut rec = AuditRecord::new(AuditKind::SpaceArtifactAdd, now)
        .with("space_id", sid)
        .with("artifact_id", aid);
    rec.ids.artifact = Some(aid.to_string());
    st.record_audit(tx, ctx, rec)?;
    st.visibility_changed();
    Ok(true)
}

/// Folds viewer `old` (public ID) into `new` (or [`OWNER_MEMBER`] when
/// `into_owner` is true) across `spaces`, `space_members`, and
/// `space_artifacts`. When both are members of the same space, keeps the
/// higher [`ShareAccess`].
pub(crate) fn fold_spaces(
    tx: &Transaction<'_>,
    old: &str,
    new: &str,
    into_owner: bool,
) -> Result<()> {
    let creator_new: Option<&str> = (!into_owner).then_some(new);
    tx.execute(
        "UPDATE spaces SET created_by = ?2 WHERE created_by = ?1",
        params![old, creator_new],
    )?;
    tx.execute(
        "UPDATE space_members SET added_by = ?2 WHERE added_by = ?1",
        params![old, creator_new],
    )?;
    tx.execute(
        "UPDATE space_artifacts SET added_by = ?2 WHERE added_by = ?1",
        params![old, creator_new],
    )?;
    let target = if into_owner { OWNER_MEMBER } else { new };
    let rows: Vec<(String, String)> = {
        let mut stmt =
            tx.prepare("SELECT space_id, access FROM space_members WHERE person_id = ?1")?;
        stmt.query_map(params![old], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (space_id, old_access) in rows {
        let existing: Option<String> = tx
            .query_row(
                "SELECT access FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                params![space_id, target],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cur) = existing {
            if ShareAccess::parse(&old_access) > ShareAccess::parse(&cur) {
                tx.execute(
                    "UPDATE space_members SET access = ?3 WHERE space_id = ?1 AND person_id = ?2",
                    params![space_id, target, old_access],
                )?;
            }
            tx.execute(
                "DELETE FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                params![space_id, old],
            )?;
        } else {
            tx.execute(
                "UPDATE space_members SET person_id = ?3 WHERE space_id = ?1 AND person_id = ?2",
                params![space_id, old, target],
            )?;
        }
    }
    Ok(())
}

impl Store {
    /// Resolves a path or request person identifier (`"owner"`, `"*owner"`,
    /// the owner's public ID, or a connected person's public ID) to the key
    /// stored in `space_members.person_id`.
    pub fn resolve_space_member_key(&self, pid: &str) -> Result<String> {
        self.with_read(|c| resolve_member_key_in(c, pid))
    }

    /// Creates a new space and enrolls `creator` (`None` for the owner) as its
    /// first `admin`, recording `space.create` under `ctx`.
    ///
    /// # Errors
    /// `invalid_space` for an invalid name or description; `limit_reached`
    /// past [`MAX_SPACES`].
    pub fn create_space(
        &self,
        ctx: &AuditCtx,
        name: &str,
        description: &str,
        creator: Option<&str>,
    ) -> Result<Space> {
        let name = check_name(name)?;
        let description = check_description(description)?;
        self.with_tx(|tx| {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM spaces", [], |r| r.get(0))?;
            if count as usize >= MAX_SPACES {
                return Err(CoreError::invalid(
                    "limit_reached",
                    format!("at most {MAX_SPACES} spaces are kept"),
                ));
            }
            let id = new_id();
            let now = self.now();
            tx.execute(
                "INSERT INTO spaces (id, name, description, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, name, description, creator, now],
            )?;
            tx.execute(
                "INSERT INTO space_members (space_id, person_id, access, added_by, created_at)
                 VALUES (?1, ?2, 'admin', ?3, ?4)",
                params![id, member_key(creator), creator, now],
            )?;
            let rec = AuditRecord::new(AuditKind::SpaceCreate, &now)
                .with("space_id", id.as_str())
                .with("name", name.as_str())
                .with("description", description.as_str());
            self.record_audit(tx, ctx, rec)?;
            Ok(Space {
                id,
                name,
                description,
                created_by: creator.map(String::from),
                created_at: now.clone(),
                updated_at: now,
            })
        })
    }

    /// Spaces `person` (`None` for the owner) belongs to, ordered by name.
    pub fn list_spaces_for(&self, person: Option<&str>) -> Result<Vec<SpaceSummary>> {
        let key = member_key(person);
        self.with_read(|c| {
            if key != OWNER_MEMBER {
                let active: bool = c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM viewers
                                     WHERE public_id = ?1 AND person = 1 AND person_revoked_at IS NULL)",
                    params![key],
                    |r| r.get(0),
                )?;
                if !active {
                    return Ok(Vec::new());
                }
            }
            let mut stmt = c.prepare(
                "SELECT s.id, s.name, s.description, sm.access, s.created_by,
                        s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM space_members m
                           LEFT JOIN viewers v ON v.public_id = m.person_id
                          WHERE m.space_id = s.id
                            AND (m.person_id = '*owner' OR (v.person = 1 AND v.person_revoked_at IS NULL))),
                        (SELECT COUNT(*) FROM space_artifacts sa
                           JOIN artifacts a ON a.id = sa.artifact_id AND a.deleted_at IS NULL
                           LEFT JOIN viewers mk ON mk.public_id = a.person
                          WHERE sa.space_id = s.id AND mk.person_revoked_at IS NULL)
                   FROM space_members sm
                   JOIN spaces s ON s.id = sm.space_id
                  WHERE sm.person_id = ?1
                  ORDER BY lower(s.name), s.id",
            )?;
            Ok(stmt
                .query_map(params![key], |r| {
                    Ok(SpaceSummary {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        description: r.get(2)?,
                        role: r.get(3)?,
                        created_by: r.get(4)?,
                        created_at: r.get(5)?,
                        updated_at: r.get(6)?,
                        member_count: r.get::<_, i64>(7)? as u64,
                        artifact_count: r.get::<_, i64>(8)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Spaces that `person` (`None` for the owner) belongs to which currently
    /// contain artifact `aid`, ordered by name.
    pub fn artifact_spaces_for(
        &self,
        aid: &str,
        person: Option<&str>,
    ) -> Result<Vec<SpaceSummary>> {
        let key = member_key(person);
        self.with_read(|c| {
            if key != OWNER_MEMBER {
                let active: bool = c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM viewers
                                     WHERE public_id = ?1 AND person = 1 AND person_revoked_at IS NULL)",
                    params![key],
                    |r| r.get(0),
                )?;
                if !active {
                    return Ok(Vec::new());
                }
            }
            let mut stmt = c.prepare(
                "SELECT s.id, s.name, s.description, sm.access, s.created_by,
                        s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM space_members m
                           LEFT JOIN viewers v ON v.public_id = m.person_id
                          WHERE m.space_id = s.id
                            AND (m.person_id = '*owner' OR (v.person = 1 AND v.person_revoked_at IS NULL))),
                        (SELECT COUNT(*) FROM space_artifacts sa
                           JOIN artifacts a ON a.id = sa.artifact_id AND a.deleted_at IS NULL
                           LEFT JOIN viewers mk ON mk.public_id = a.person
                          WHERE sa.space_id = s.id AND mk.person_revoked_at IS NULL)
                   FROM space_members sm
                   JOIN spaces s ON s.id = sm.space_id
                   JOIN space_artifacts sa_this ON sa_this.space_id = s.id AND sa_this.artifact_id = ?2
                  WHERE sm.person_id = ?1
                  ORDER BY lower(s.name), s.id",
            )?;
            Ok(stmt
                .query_map(params![key, aid], |r| {
                    Ok(SpaceSummary {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        description: r.get(2)?,
                        role: r.get(3)?,
                        created_by: r.get(4)?,
                        created_at: r.get(5)?,
                        updated_at: r.get(6)?,
                        member_count: r.get::<_, i64>(7)? as u64,
                        artifact_count: r.get::<_, i64>(8)? as u64,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Space `sid`'s metadata, or `None` when no such space exists.
    pub fn get_space(&self, sid: &str) -> Result<Option<Space>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT id, name, description, created_by, created_at, updated_at
                   FROM spaces WHERE id = ?1",
                params![sid],
                row_to_space,
            )
            .optional()?)
        })
    }

    /// `person`'s (`None` for the owner) active role in space `sid`, or `None`
    /// when the space does not exist, `person` is not a member, or `person` is
    /// revoked.
    pub fn space_role(&self, sid: &str, person: Option<&str>) -> Result<Option<ShareAccess>> {
        let key = member_key(person);
        self.with_read(|c| {
            if key != OWNER_MEMBER {
                let active: bool = c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM viewers
                                     WHERE public_id = ?1 AND person = 1 AND person_revoked_at IS NULL)",
                    params![key],
                    |r| r.get(0),
                )?;
                if !active {
                    return Ok(None);
                }
            }
            let access: Option<String> = c
                .query_row(
                    "SELECT access FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                    params![sid, key],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(access.and_then(|s| ShareAccess::parse(&s)))
        })
    }

    /// Active members of space `sid`, oldest first.
    pub fn space_members(&self, sid: &str) -> Result<Vec<SpaceMember>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(&format!(
                "{MEMBER_SELECT}
                  WHERE sm.space_id = ?1
                    AND (sm.person_id = '*owner' OR (v.person = 1 AND v.person_revoked_at IS NULL))
                  ORDER BY sm.created_at, sm.person_id"
            ))?;
            Ok(stmt
                .query_map(params![sid], row_to_member)?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Live, non-taken-down artifact IDs belonging to space `sid`, most
    /// recently updated first.
    pub fn space_artifact_ids(&self, sid: &str) -> Result<Vec<String>> {
        self.with_read(|c| space_artifact_ids_in(c, sid))
    }

    /// Who added artifact `aid` to space `sid`: `None` when not in the space,
    /// `Some(None)` when added by the owner, `Some(Some(pid))` when added by a
    /// connected person.
    pub fn space_artifact_added_by(&self, sid: &str, aid: &str) -> Result<Option<Option<String>>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT added_by FROM space_artifacts WHERE space_id = ?1 AND artifact_id = ?2",
                params![sid, aid],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Updates space `sid`'s name and/or description, recording `space.update`
    /// under `ctx`.
    ///
    /// # Errors
    /// `NotFound` when no such space exists; `invalid_space` for invalid text.
    pub fn update_space(
        &self,
        ctx: &AuditCtx,
        sid: &str,
        name: Option<&str>,
        description: Option<&str>,
    ) -> Result<Space> {
        let name = name.map(check_name).transpose()?;
        let description = description.map(check_description).transpose()?;
        self.with_tx(|tx| {
            let cur: Space = tx
                .query_row(
                    "SELECT id, name, description, created_by, created_at, updated_at
                       FROM spaces WHERE id = ?1",
                    params![sid],
                    row_to_space,
                )
                .optional()?
                .ok_or(CoreError::NotFound)?;
            let new_name = name.as_deref().unwrap_or(&cur.name);
            let new_desc = description.as_deref().unwrap_or(&cur.description);
            let mut fields = Map::new();
            if new_name != cur.name {
                fields.insert("name".into(), json!(new_name));
            }
            if new_desc != cur.description {
                fields.insert("description".into(), json!(new_desc));
            }
            if fields.is_empty() {
                return Ok(cur);
            }
            let now = self.now();
            tx.execute(
                "UPDATE spaces SET name = ?2, description = ?3, updated_at = ?4 WHERE id = ?1",
                params![sid, new_name, new_desc, now],
            )?;
            let rec = AuditRecord::new(AuditKind::SpaceUpdate, &now)
                .with("space_id", sid)
                .with("fields", Value::Object(fields));
            self.record_audit(tx, ctx, rec)?;
            Ok(Space {
                id: cur.id,
                name: new_name.to_string(),
                description: new_desc.to_string(),
                created_by: cur.created_by,
                created_at: cur.created_at,
                updated_at: now,
            })
        })
    }

    /// Deletes space `sid` (cascading `space_members` and `space_artifacts`,
    /// never deleting the artifacts themselves), calls `visibility_changed`,
    /// and records `space.delete` under `ctx`. Returns the live artifact IDs
    /// that belonged to the space.
    ///
    /// # Errors
    /// `NotFound` when no such space exists.
    pub fn delete_space(&self, ctx: &AuditCtx, sid: &str) -> Result<Vec<String>> {
        self.with_tx(|tx| {
            let name: String = tx
                .query_row("SELECT name FROM spaces WHERE id = ?1", params![sid], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or(CoreError::NotFound)?;
            let artifacts = space_artifact_ids_in(tx, sid)?;
            tx.execute("DELETE FROM spaces WHERE id = ?1", params![sid])?;
            let rec = AuditRecord::new(AuditKind::SpaceDelete, self.now())
                .with("space_id", sid)
                .with("name", name)
                .with("artifacts", artifacts.len() as u64);
            self.record_audit(tx, ctx, rec)?;
            self.visibility_changed();
            Ok(artifacts)
        })
    }

    /// Adds `target` to space `sid` at `access`, or updates their access if
    /// already a member, recording `space.member_set` under `ctx`. Returns the
    /// resulting [`SpaceMember`] and the space's live artifact IDs.
    ///
    /// # Errors
    /// `NotFound` when no such space exists; `unknown_person` when `target`
    /// names no active person; `last_admin` when demoting the space's last
    /// active admin; `limit_reached` past [`MAX_MEMBERS_PER_SPACE`].
    pub fn set_space_member(
        &self,
        ctx: &AuditCtx,
        sid: &str,
        target: &SpaceTarget,
        access: ShareAccess,
        added_by: Option<&str>,
    ) -> Result<(SpaceMember, Vec<String>)> {
        self.with_tx(|tx| {
            space_exists(tx, sid)?;
            let person_key = resolve_target_in(tx, target)?;
            let existing: Option<String> = tx
                .query_row(
                    "SELECT access FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                    params![sid, person_key],
                    |r| r.get(0),
                )
                .optional()?;
            let now = self.now();
            match existing {
                Some(cur) => {
                    if cur == "admin"
                        && access != ShareAccess::Admin
                        && active_admin_count(tx, sid)? <= 1
                    {
                        return Err(CoreError::invalid(
                            "last_admin",
                            "a space needs at least one admin",
                        ));
                    }
                    tx.execute(
                        "UPDATE space_members SET access = ?3 WHERE space_id = ?1 AND person_id = ?2",
                        params![sid, person_key, access.as_str()],
                    )?;
                }
                None => {
                    let count: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM space_members WHERE space_id = ?1",
                        params![sid],
                        |r| r.get(0),
                    )?;
                    if count as usize >= MAX_MEMBERS_PER_SPACE {
                        return Err(CoreError::invalid(
                            "limit_reached",
                            format!("a space holds at most {MAX_MEMBERS_PER_SPACE} members"),
                        ));
                    }
                    tx.execute(
                        "INSERT INTO space_members (space_id, person_id, access, added_by, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![sid, person_key, access.as_str(), added_by, now],
                    )?;
                }
            }
            tx.execute(
                "UPDATE spaces SET updated_at = ?2 WHERE id = ?1",
                params![sid, now],
            )?;
            let member = tx.query_row(
                &format!("{MEMBER_SELECT} WHERE sm.space_id = ?1 AND sm.person_id = ?2"),
                params![sid, person_key],
                row_to_member,
            )?;
            let rec = AuditRecord::new(AuditKind::SpaceMemberSet, &now)
                .with("space_id", sid)
                .with("person", member.person_id.as_str())
                .with("access", access.as_str());
            self.record_audit(tx, ctx, rec)?;
            let artifacts = space_artifact_ids_in(tx, sid)?;
            self.visibility_changed();
            Ok((member, artifacts))
        })
    }

    /// Removes `pid` (resolved via [`resolve_member_key_in`]) from space `sid`,
    /// recording `space.member_remove` under `ctx`. Returns the space's live
    /// artifact IDs.
    ///
    /// # Errors
    /// `NotFound` when the space or membership does not exist; `last_admin`
    /// when removing the space's last active admin.
    pub fn remove_space_member(&self, ctx: &AuditCtx, sid: &str, pid: &str) -> Result<Vec<String>> {
        self.with_tx(|tx| {
            space_exists(tx, sid)?;
            let person_key = resolve_member_key_in(tx, pid)?;
            let existing: Option<String> = tx
                .query_row(
                    "SELECT access FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                    params![sid, person_key],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(cur) = existing else {
                return Err(CoreError::NotFound);
            };
            if cur == "admin" && active_admin_count(tx, sid)? <= 1 {
                return Err(CoreError::invalid(
                    "last_admin",
                    "a space needs at least one admin",
                ));
            }
            let now = self.now();
            tx.execute(
                "DELETE FROM space_members WHERE space_id = ?1 AND person_id = ?2",
                params![sid, person_key],
            )?;
            tx.execute(
                "UPDATE spaces SET updated_at = ?2 WHERE id = ?1",
                params![sid, now],
            )?;
            let audit_person = if person_key == OWNER_MEMBER {
                tx.query_row("SELECT public_id FROM viewers WHERE owner = 1", [], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
                .unwrap_or_else(|| "owner".to_string())
            } else {
                person_key
            };
            let rec = AuditRecord::new(AuditKind::SpaceMemberRemove, &now)
                .with("space_id", sid)
                .with("person", audit_person);
            self.record_audit(tx, ctx, rec)?;
            let artifacts = space_artifact_ids_in(tx, sid)?;
            self.visibility_changed();
            Ok(artifacts)
        })
    }

    /// Adds artifact `aid` to space `sid`, recording `space.artifact_add`
    /// under `ctx`. Returns `true` if newly added, `false` if already present.
    pub fn add_space_artifact(
        &self,
        ctx: &AuditCtx,
        sid: &str,
        aid: &ArtifactId,
        added_by: Option<&str>,
    ) -> Result<bool> {
        self.with_tx(|tx| add_space_artifact_in(self, tx, ctx, sid, aid.as_str(), added_by))
    }

    /// Removes artifact `aid` from space `sid`, recording
    /// `space.artifact_remove` under `ctx`.
    ///
    /// # Errors
    /// `NotFound` when the space or association does not exist.
    pub fn remove_space_artifact(&self, ctx: &AuditCtx, sid: &str, aid: &ArtifactId) -> Result<()> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "DELETE FROM space_artifacts WHERE space_id = ?1 AND artifact_id = ?2",
                params![sid, aid.as_str()],
            )?;
            if n == 0 {
                return Err(CoreError::NotFound);
            }
            let now = self.now();
            tx.execute(
                "UPDATE spaces SET updated_at = ?2 WHERE id = ?1",
                params![sid, now],
            )?;
            let mut rec = AuditRecord::new(AuditKind::SpaceArtifactRemove, &now)
                .with("space_id", sid)
                .with("artifact_id", aid.as_str());
            rec.ids.artifact = Some(aid.as_str().to_string());
            self.record_audit(tx, ctx, rec)?;
            self.visibility_changed();
            Ok(())
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::github::GitHubUser;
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
            name: Some(login.into()),
            avatar_url: None,
        }
    }

    fn hosted_pair() -> (tempfile::TempDir, Store, String, String) {
        let (d, st) = store();
        st.hosted_setup(DAEMON, "Ada").unwrap();
        let sam = st
            .github_sign_in(DAEMON, &gh(7, "sam-lee"), false)
            .unwrap()
            .0
            .who
            .viewer
            .public_id;
        let mia = st
            .github_sign_in(DAEMON, &gh(8, "mia-k"), false)
            .unwrap()
            .0
            .who
            .viewer
            .public_id;
        (d, st, sam, mia)
    }

    #[test]
    fn space_crud_membership_last_admin_and_cascade_without_deleting_artifacts() {
        let (_d, st, sam, mia) = hosted_pair();
        let a = artifact(&st, None);
        let sp = st
            .create_space(DAEMON, "Design Team", "Shared mockups", None)
            .unwrap();
        assert!(clax_core::spaces::is_id(&sp.id));
        assert_eq!(
            st.space_role(&sp.id, None).unwrap(),
            Some(ShareAccess::Admin)
        );
        assert_eq!(st.space_role(&sp.id, Some(&sam)).unwrap(), None);

        // Last admin cannot demote or remove themselves.
        assert_eq!(
            code_of(st.set_space_member(
                DAEMON,
                &sp.id,
                &SpaceTarget::Owner,
                ShareAccess::Editor,
                None
            )),
            "last_admin"
        );
        assert_eq!(
            code_of(st.remove_space_member(DAEMON, &sp.id, "owner")),
            "last_admin"
        );

        // Add Sam via GitHub login as editor, add artifact -> Sam can update it.
        let (sam_m, _) = st
            .set_space_member(
                DAEMON,
                &sp.id,
                &SpaceTarget::GitHub("@Sam-Lee".into()),
                ShareAccess::Editor,
                None,
            )
            .unwrap();
        assert_eq!(sam_m.person_id, sam);
        assert_eq!(sam_m.access, "editor");
        assert!(st.add_space_artifact(DAEMON, &sp.id, &a, None).unwrap());
        assert!(
            !st.add_space_artifact(DAEMON, &sp.id, &a, None).unwrap(),
            "idempotent re-add"
        );
        let own = |_: &str| false;
        assert!(st.person_rights(&sam).unwrap().allows(
            RightType::Artifacts,
            "update",
            Some(a.as_str()),
            &own
        ));
        assert!(!st.person_rights(&sam).unwrap().allows(
            RightType::Artifacts,
            "delete",
            Some(a.as_str()),
            &own
        ));
        assert_eq!(
            st.effective_share_access(a.as_str(), Some(&sam)).unwrap(),
            Some(ShareAccess::Editor)
        );

        // Promote Mia to admin; now owner can leave.
        st.set_space_member(
            DAEMON,
            &sp.id,
            &SpaceTarget::Person(mia.clone()),
            ShareAccess::Admin,
            None,
        )
        .unwrap();
        assert!(st.has_admin_share(a.as_str(), Some(&mia)).unwrap());
        assert!(
            st.artifact_administered_by(a.as_str(), Some(&mia), true)
                .unwrap()
        );
        st.remove_space_member(DAEMON, &sp.id, "owner").unwrap();
        assert_eq!(st.space_role(&sp.id, None).unwrap(), None);

        // Rename & update description.
        let updated = st
            .update_space(DAEMON, &sp.id, Some("Product Design"), Some("Updated"))
            .unwrap();
        assert_eq!(updated.name, "Product Design");
        assert_eq!(updated.description, "Updated");

        // Deleting space cascades memberships/associations, leaves artifact alive.
        let affected = st.delete_space(DAEMON, &sp.id).unwrap();
        assert_eq!(affected, vec![a.as_str().to_string()]);
        assert!(st.get_space(&sp.id).unwrap().is_none());
        assert!(
            st.get_artifact(&a).unwrap().is_some(),
            "artifact stays live"
        );
        assert_eq!(
            st.effective_share_access(a.as_str(), Some(&sam)).unwrap(),
            None
        );
        assert!(!st.has_admin_share(a.as_str(), Some(&mia)).unwrap());
    }

    #[test]
    fn revoked_members_and_deleted_artifacts_lose_space_access() {
        let (_d, st, sam, mia) = hosted_pair();
        let a = artifact(&st, None);
        let sp = st.create_space(DAEMON, "Ops", "", None).unwrap();
        st.set_space_member(
            DAEMON,
            &sp.id,
            &SpaceTarget::Person(sam.clone()),
            ShareAccess::Admin,
            None,
        )
        .unwrap();
        st.add_space_artifact(DAEMON, &sp.id, &a, None).unwrap();

        // Revoking Sam immediately removes space role & effective access.
        st.revoke_person(DAEMON, &sam).unwrap();
        assert_eq!(st.space_role(&sp.id, Some(&sam)).unwrap(), None);
        assert_eq!(
            st.effective_share_access(a.as_str(), Some(&sam)).unwrap(),
            None
        );
        assert!(st.list_spaces_for(Some(&sam)).unwrap().is_empty());
        // Cannot add a revoked person to a space.
        let sp2 = st.create_space(DAEMON, "Ops 2", "", None).unwrap();
        assert_eq!(
            code_of(st.set_space_member(
                DAEMON,
                &sp2.id,
                &SpaceTarget::Person(sam.clone()),
                ShareAccess::Viewer,
                None
            )),
            "unknown_person"
        );
        // Owner is still the sole active admin of sp because Sam is revoked.
        assert_eq!(
            code_of(st.remove_space_member(DAEMON, &sp.id, "owner")),
            "last_admin"
        );

        // Mia sees the artifact while live; soft-deleting artifact removes it from space.
        st.set_space_member(
            DAEMON,
            &sp.id,
            &SpaceTarget::Person(mia.clone()),
            ShareAccess::Viewer,
            None,
        )
        .unwrap();
        assert_eq!(st.space_artifact_ids(&sp.id).unwrap(), vec![a.as_str()]);
        st.delete_artifact(DAEMON, &a).unwrap();
        assert!(st.space_artifact_ids(&sp.id).unwrap().is_empty());
        assert_eq!(
            st.effective_share_access(a.as_str(), Some(&mia)).unwrap(),
            None
        );
    }

    #[test]
    fn owner_gets_space_access_on_another_persons_artifact_without_viewer_row() {
        // On a local store (no owner viewer row yet), owner is stored as '*owner'.
        let (_d, st) = store();
        let a = artifact(&st, None);
        let sp = st.create_space(DAEMON, "Local Space", "", None).unwrap();
        assert_eq!(
            st.space_role(&sp.id, None).unwrap(),
            Some(ShareAccess::Admin)
        );
        let members = st.space_members(&sp.id).unwrap();
        assert_eq!(members.len(), 1);
        assert!(members[0].is_owner);
        assert_eq!(members[0].person_id, "owner");
        st.add_space_artifact(DAEMON, &sp.id, &a, None).unwrap();
        assert_eq!(
            st.effective_share_access(a.as_str(), None).unwrap(),
            Some(ShareAccess::Admin)
        );
        let rights = st.share_rights_of_person(None).unwrap();
        assert!(rights.allows(RightType::Artifacts, "delete", Some(a.as_str()), &|_| false));
    }
}
