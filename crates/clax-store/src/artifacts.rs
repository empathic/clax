//! Artifact metadata, creation, versions, and file lookup.

use super::Store;
use super::changelog::{fill_addresses, link_version};
use super::live::{LivePage, live_page_of_conn};
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord, content_manifest_sha256, sha256_hex};
use clax_core::content::{NewFile, VersionMeta, VersionWrite};
use clax_core::live::KIND_LIVE;
use clax_core::model::ARTIFACT_TEXT_FIELDS;
use clax_core::model::{
    Artifact, ArtifactAuthors, FileMeta, ForkedFrom, LEGACY_CONTRACT, Version, VersionAuthors,
};
use clax_core::publish::{DecodedFile, FileChange, INDEX, RestoreDeclaration, ValidatedPublish};
use clax_core::visibility::OWNER;
use clax_core::visibility::{Author, file_authors};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{OptionalExtension, Row, params};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Default, Clone)]
pub struct MetaPatch {
    pub title: Option<String>,
    /// With `title`: it is what to show in place of a title of the
    /// artifact's own (its page's `<title>`, else `Untitled`), and the
    /// artifact becomes untitled ([`Artifact::untitled`]); without, `title`
    /// is its own.
    pub untitled: bool,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub pinned: Option<bool>,
    /// A full-set capabilities declaration that replaces the stored one.
    pub capabilities: Option<serde_json::Value>,
    /// Who sets the text fields (spec §8.2); `None`: the owner.
    pub by: Option<Author>,
    /// A page sets them: its page's authors are added.
    pub via_page: bool,
}

/// The `artifact.create` record of `a` (spec §6.1), at `at`: with
/// `forked_from {artifact_id, n}` (and the source as its second artifact)
/// when `a` was made from another artifact.
pub(super) fn create_record(a: &Artifact, at: &str) -> AuditRecord {
    let mut r = AuditRecord::new(AuditKind::ArtifactCreate, at)
        .with("title", a.title.as_str())
        .with("kind", a.kind.as_str())
        .with("icon", a.icon.clone())
        .with("capabilities", a.capabilities.clone())
        .with("contract_version", a.contract_version.as_str());
    if let Some(f) = &a.forked_from {
        r = r.with(
            "forked_from",
            serde_json::json!({"artifact_id": f.artifact_id, "n": f.version}),
        );
        r.ids.artifact2 = Some(f.artifact_id.clone());
    }
    r.ids.artifact = Some(a.id.clone());
    r
}

/// The record of version `v` of `a` (spec §6.1, §6.3): `version.publish`,
/// or `live.snapshot` with the page's origin and path when `page` is the
/// live page it was written to. Each file names its `sha256:` hash, size and
/// type; `carried` are the paths taken unchanged from the previous version;
/// `by_page` whether the page wrote it (`None`: not known, as in the
/// backfill).
pub(super) fn version_record(
    a: &Artifact,
    v: &Version,
    carried: &[String],
    by_page: Option<bool>,
    page: Option<&LivePage>,
) -> AuditRecord {
    let files: serde_json::Map<String, serde_json::Value> = v
        .files
        .iter()
        .map(|(path, m)| {
            (
                path.clone(),
                serde_json::json!({
                    "sha256": m.sha256.as_ref().map(|h| format!("sha256:{h}")),
                    "size": m.size,
                    "content_type": m.content_type,
                }),
            )
        })
        .collect();
    let kind = if page.is_some() {
        AuditKind::LiveSnapshot
    } else {
        AuditKind::VersionPublish
    };
    let mut r = AuditRecord::new(kind, v.created_at.as_str())
        .with("n", v.n)
        .with("label", v.label.clone())
        .with("note", v.note.clone())
        .with("title", a.title.as_str())
        .with("files", files)
        .with("content_sha256", v.content_sha256.clone())
        .with("carried", carried.to_vec())
        .with("addresses", v.addresses.clone())
        .with("by_page", by_page);
    if let Some(p) = page {
        r = r
            .with("origin", p.origin.as_str())
            .with("path", p.path.as_str());
        r.ids.origin = Some(p.origin.clone());
    }
    r.ids.artifact = Some(a.id.clone());
    r
}

/// The `artifact.delete` record of `aid` (spec §6.1): its title and
/// current version when deleted, at `at`.
pub(super) fn delete_record(at: &str, aid: &str, title: &str, current: u32) -> AuditRecord {
    let mut rec = AuditRecord::new(AuditKind::ArtifactDelete, at)
        .with("title", title)
        .with("current_version", current);
    rec.ids.artifact = Some(aid.to_string());
    rec
}

/// A stored JSON column that does not parse, as found by [`Store::corrupt_rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorruptRow {
    pub artifact_id: String,
    /// The version, for `versions.files_json`; `None` for artifact columns.
    pub version: Option<u32>,
    pub column: &'static str,
}

/// Parses the JSON text column `column`; malformed JSON yields `Corrupt` naming
/// the row, carried inside `Ok` so callers can skip or report it.
fn json_column<T: serde::de::DeserializeOwned>(
    r: &Row<'_>,
    column: &'static str,
    artifact_id: &str,
    version: Option<u32>,
) -> rusqlite::Result<Result<T>> {
    let text: String = r.get(column)?;
    Ok(serde_json::from_str(&text).map_err(|_| CoreError::Corrupt {
        artifact_id: artifact_id.to_string(),
        column,
        version,
    }))
}

/// Reads an artifact row; the inner result is `Corrupt` when a JSON column is malformed.
pub(super) fn row_to_artifact(r: &Row<'_>) -> rusqlite::Result<Result<Artifact>> {
    let id: String = r.get("id")?;
    let capabilities = match json_column(r, "capabilities_json", &id, None)? {
        Ok(c) => c,
        Err(e) => return Ok(Err(e)),
    };
    let text = match r.get::<_, Option<String>>("text_authors_json")? {
        None => None,
        Some(_) => match json_column(r, "text_authors_json", &id, None)? {
            Ok(t) => Some(t),
            Err(e) => return Ok(Err(e)),
        },
    };
    Ok(Ok(Artifact {
        id,
        title: r.get("title")?,
        untitled: r.get::<_, i64>("untitled")? != 0,
        description: r.get("description")?,
        icon: r.get("icon")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        current_version: r.get("current_version")?,
        pinned: r.get::<_, i64>("pinned")? != 0,
        capabilities,
        contract_version: r.get("contract_version")?,
        owner_session_id: r.get("owner_session_id")?,
        kind: r.get("kind")?,
        authors: ArtifactAuthors {
            creator: r.get("person")?,
            text,
        },
        forked_from: match (
            r.get::<_, Option<String>>("forked_from_id")?,
            r.get::<_, Option<u32>>("forked_from_version")?,
        ) {
            (Some(artifact_id), Some(version)) => Some(ForkedFrom {
                artifact_id,
                version,
            }),
            _ => None,
        },
        tags: tags_of(r.get::<_, Option<String>>("tags_json")?.as_deref()),
        legacy_paths: r.get::<_, i64>("legacy_paths")? != 0,
    }))
}

/// The tags in `tags_json` (`[[id, name, colour], …]`, the artifact SELECT's
/// column), sorted by name as [`clax_core::tags::fold`] folds it; a value
/// that does not parse (none is written but by SQLite) is no tags.
fn tags_of(json: Option<&str>) -> Vec<clax_core::tags::TagRef> {
    let rows: Vec<(String, String, String)> = json
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let mut tags: Vec<clax_core::tags::TagRef> = rows
        .into_iter()
        .map(|(id, name, colour)| clax_core::tags::TagRef { id, name, colour })
        .collect();
    tags.sort_by_cached_key(|t| (clax_core::tags::fold(&t.name), t.id.clone()));
    tags
}

/// Keeps the readable rows, logging and dropping the corrupt ones.
fn skip_corrupt<T>(rows: Vec<Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        match row {
            Ok(v) => out.push(v),
            Err(CoreError::Corrupt {
                artifact_id,
                column,
                version,
            }) => {
                tracing::warn!(artifact_id, column, version, "skipping corrupt row");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// An artifact's columns, `kind` served as `external` for an external
/// artifact (`crate::external`), whose row keeps `html`.
pub(super) const SELECT: &str =
    "SELECT id, title, description, icon, created_at, updated_at, current_version,
    owner_session_id, pinned, capabilities_json, contract_version,
    CASE WHEN EXISTS (SELECT 1 FROM external_artifacts x WHERE x.artifact_id = artifacts.id)
         THEN 'external' ELSE kind END AS kind, person,
    text_authors_json, forked_from_id, forked_from_version, legacy_paths, untitled,
    (SELECT json_group_array(json_array(g.id, g.name, g.colour))
       FROM artifact_tags x JOIN tags g ON g.id = x.tag_id
      WHERE x.artifact_id = artifacts.id) AS tags_json
    FROM artifacts";

/// The live artifact `id` (not deleted, at least one version) on `c`, or `None`.
pub(crate) fn live_artifact_in(c: &rusqlite::Connection, id: &str) -> Result<Option<Artifact>> {
    c.prepare_cached(&format!(
        "{SELECT} WHERE id = ?1 AND deleted_at IS NULL AND current_version > 0"
    ))?
    .query_row(params![id], row_to_artifact)
    .optional()?
    .transpose()
}

impl Store {
    /// The live artifact `id` (not deleted, at least one version), or `None`.
    ///
    /// # Errors
    /// `Corrupt` when its `capabilities_json` is malformed.
    pub fn get_artifact(&self, id: &ArtifactId) -> Result<Option<Artifact>> {
        self.with_read(|c| live_artifact_in(c, id.as_str()))
    }

    /// Live artifacts (not deleted, at least one version, not hidden
    /// drafts, not followed remote artifacts' mirrors): pinned first, then
    /// most recently updated, ties broken by ID.
    /// Rows with a malformed JSON column are logged and left out (see
    /// [`Store::corrupt_rows`]).
    pub fn list_artifacts(&self) -> Result<Vec<Artifact>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(&format!(
                "{SELECT} WHERE deleted_at IS NULL AND current_version > 0 AND hidden = 0
                   AND remote_mirror = 0
                 ORDER BY pinned DESC, updated_at DESC, id"
            ))?;
            let rows = stmt.query_map([], row_to_artifact)?;
            skip_corrupt(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Pins or unpins the artifact, recorded as `artifact.update` under `ctx`.
    pub fn set_pinned(&self, ctx: &AuditCtx, id: &ArtifactId, pinned: bool) -> Result<Artifact> {
        self.update_meta(
            ctx,
            id,
            MetaPatch {
                pinned: Some(pinned),
                ..Default::default()
            },
        )
    }

    /// Turns the artifact's Comments switch on or off, recorded as
    /// `artifact.update` (field `comments`) under `ctx`, even when it had
    /// that value already (an explicit request). While it is off, every
    /// new thread and comment on it is refused `comments_off`, in the
    /// transaction that would write it (a keyed write's replay still
    /// answers what it made); existing threads stay readable.
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist or is deleted.
    pub fn set_comments(&self, ctx: &AuditCtx, id: &ArtifactId, on: bool) -> Result<()> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "UPDATE artifacts SET comments = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![id.as_str(), on],
            )?;
            if n == 0 {
                return Err(CoreError::NotFound);
            }
            let mut rec = AuditRecord::new(AuditKind::ArtifactUpdate, self.now())
                .with("fields", serde_json::json!({ "comments": on }));
            rec.ids.artifact = Some(id.as_str().to_string());
            self.record_audit(tx, ctx, rec).map(drop)
        })
    }

    /// Whether the artifact's Comments switch is on (it is unless turned
    /// off).
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist or is deleted.
    pub fn comments_on(&self, id: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            c.query_row(
                "SELECT comments FROM artifacts WHERE id = ?1 AND deleted_at IS NULL",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(CoreError::NotFound)
        })
    }

    /// Overwrites each field that is `Some` in `patch` (a `capabilities` value
    /// replaces the whole declaration; `{}` clears it) and leaves the others
    /// untouched; any other field therefore cannot be cleared through this
    /// call. The caller validates `capabilities`; this call refuses a read
    /// declaration naming the artifact itself
    /// ([`ReadDecl::from_capabilities`](clax_core::db::ReadDecl::from_capabilities)). Does not
    /// bump `updated_at` (metadata edits are not new content). Recorded,
    /// in the same transaction, as `artifact.update` under `ctx`, naming in
    /// `fields` each field the patch sets, even to the value it had (an
    /// explicit request); a patch that sets nothing records nothing. A
    /// patch that changes the declaration of a seeded quickstart stops
    /// Clax's updates to it for good, in the same transaction
    /// ([`super::quickstart::stop_in`]), so a later release never puts back
    /// a name the patch removed.
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist or is deleted;
    /// `invalid_capabilities` when `db.read` or `db.share.read` names it.
    pub fn update_meta(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        patch: MetaPatch,
    ) -> Result<Artifact> {
        if let Some(caps) = &patch.capabilities {
            clax_core::db::ReadDecl::from_capabilities(caps, id.as_str())?;
        }
        self.with_tx(|tx| {
            let Some(before) = tx
                .query_row(
                    &format!("{SELECT} WHERE id = ?1 AND deleted_at IS NULL"),
                    params![id.as_str()],
                    row_to_artifact,
                )
                .optional()?
                .transpose()?
            else {
                return Err(CoreError::NotFound);
            };
            if let Some(caps) = &patch.capabilities {
                clax_core::contract::check(
                    clax_core::contract::parse_root(&before.contract_version),
                    caps,
                    clax_core::contract::Served::get(),
                )?;
            }
            // The fields it sets are the patcher's now, and a page's
            // patch also its page's authors' (spec §8.2).
            let set: Vec<&str> = ARTIFACT_TEXT_FIELDS
                .into_iter()
                .zip([
                    patch.title.is_some(),
                    patch.description.is_some(),
                    patch.icon.is_some(),
                    patch.capabilities.is_some(),
                ])
                .filter_map(|(f, g)| g.then_some(f))
                .collect();
            let mut by = tokens([patch.by.clone().unwrap_or(Author::Owner)]);
            if patch.via_page {
                for t in page_authors_in(tx, id.as_str())? {
                    if !by.contains(&t) {
                        by.push(t);
                    }
                }
            }
            let text = if set.is_empty() {
                before
                    .authors
                    .text
                    .as_ref()
                    .map(|t| serde_json::to_string(t).expect("serialisable map"))
            } else {
                text_authors(
                    before.authors.text.clone(),
                    before.authors.creator.as_deref(),
                    &set,
                    &by,
                )
            };
            tx.execute(
                "UPDATE artifacts SET
                    title = COALESCE(?2, title),
                    description = COALESCE(?3, description),
                    icon = COALESCE(?4, icon),
                    pinned = COALESCE(?5, pinned),
                    capabilities_json = COALESCE(?6, capabilities_json),
                    text_authors_json = ?7,
                    untitled = CASE WHEN ?2 IS NULL THEN untitled ELSE ?8 END
                 WHERE id = ?1 AND deleted_at IS NULL",
                params![
                    id.as_str(),
                    patch.title,
                    patch.description,
                    patch.icon,
                    patch.pinned.map(|b| b as i64),
                    patch.capabilities.as_ref().map(|c| c.to_string()),
                    text,
                    patch.untitled,
                ],
            )?;
            if let Some(caps) = &patch.capabilities {
                // The current version keeps the declaration the artifact
                // now has, so the two never disagree.
                tx.execute(
                    "UPDATE versions SET capabilities_json = ?2
                     WHERE artifact_id = ?1
                       AND n = (SELECT current_version FROM artifacts WHERE id = ?1)",
                    params![id.as_str(), caps.to_string()],
                )?;
            }
            let mut fields = serde_json::Map::new();
            let mut set = |k: &str, v: Option<serde_json::Value>| {
                if let Some(v) = v {
                    fields.insert(k.to_string(), v);
                }
            };
            // An untitled artifact's title is recorded as null: it has none.
            set(
                "title",
                patch.title.clone().map(|t| match patch.untitled {
                    true => serde_json::Value::Null,
                    false => t.into(),
                }),
            );
            set("description", patch.description.clone().map(Into::into));
            set("icon", patch.icon.clone().map(Into::into));
            set("pinned", patch.pinned.map(Into::into));
            set("capabilities", patch.capabilities.clone());
            if let Some(caps) = &patch.capabilities {
                self.drop_undeclared_grants(tx, ctx, id, caps)?;
                super::capability_approvals::narrow_in(self, tx, ctx, id, caps)?;
                if *caps != before.capabilities {
                    super::quickstart::stop_in(tx, id, &self.now())?;
                }
            }
            if !fields.is_empty() {
                let mut rec =
                    AuditRecord::new(AuditKind::ArtifactUpdate, self.now()).with("fields", fields);
                rec.ids.artifact = Some(id.as_str().to_string());
                self.record_audit(tx, ctx, rec)?;
            }
            tx.query_row(
                &format!("{SELECT} WHERE id = ?1"),
                params![id.as_str()],
                row_to_artifact,
            )?
        })
    }

    /// Marks the artifact deleted, then removes its directory. Once the row is
    /// marked the delete has happened: a missing directory is fine, and any other
    /// removal failure is logged and leaves orphaned files rather than an error.
    /// The mark is recorded, in its transaction, as `artifact.delete` under
    /// `ctx`, with the title and current version it had.
    ///
    /// # Errors
    /// `NotFound` when the artifact does not exist or is already deleted.
    pub fn delete_artifact(&self, ctx: &AuditCtx, id: &ArtifactId) -> Result<()> {
        self.block_on(self.delete_artifact_async(ctx, id))
    }

    /// [`Store::delete_artifact`], awaiting its content store: the mark's
    /// transaction commits, then the artifact's content is removed (a
    /// failure there is logged, and leaves only unreferenced content).
    pub async fn delete_artifact_async(&self, ctx: &AuditCtx, id: &ArtifactId) -> Result<()> {
        let _lock = self.lock_content(id).await?;
        self.with_tx(|tx| {
            let now = self.now();
            // An external artifact's row goes with the mark (a trigger
            // drops it): what it was is journaled first.
            let external: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT external_id, metadata_json FROM external_artifacts WHERE artifact_id = ?1",
                    params![id.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((title, current)) = tx
                .query_row(
                    "UPDATE artifacts SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL
                     RETURNING title, current_version",
                    params![id.as_str(), now],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)),
                )
                .optional()?
            else {
                return Err(CoreError::NotFound);
            };
            self.record_audit(tx, ctx, delete_record(&now, id.as_str(), &title, current))?;
            if let Some((external_id, meta)) = external {
                let mut r = AuditRecord::new(AuditKind::ExternalDelete, now.as_str())
                    .with("external_id", external_id)
                    .with(
                        "metadata_sha256",
                        clax_core::queue::metadata_sha256(meta.as_deref().unwrap_or("null")),
                    );
                r.ids.artifact = Some(id.as_str().to_string());
                self.record_audit(tx, ctx, r)?;
            }
            self.artifact_going_tx(tx, id.as_str())?;
            super::approvals::withdraw_artifact_in(self, tx, ctx, id.as_str(), &now)?;
            super::elevations::drop_artifact_in(self, tx, ctx, id.as_str())?;
            tx.execute(
                "DELETE FROM docs WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM doc_authors WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM artifact_tags WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM leases WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM viewer_seen WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM version_threads WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM viewer_threads WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM mentions WHERE comment_id IN (SELECT c.id FROM comments c
                    JOIN threads t ON t.id = c.thread_id WHERE t.artifact_id = ?1)",
                params![id.as_str()],
            )?;
            // A batch's threads may have moved to another live page since:
            // they keep their send record, and so does the batch.
            tx.execute(
                "DELETE FROM batch_threads WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM send_batches WHERE artifact_id = ?1
                    AND NOT EXISTS(SELECT 1 FROM batch_threads WHERE batch_id = send_batches.id)",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM live_pages WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM live_merged_pages WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            // Pages a join merged into this one are released: listed and
            // deletable again, never left hidden (spec §7.2).
            tx.execute(
                "UPDATE live_merged_pages SET merged_into = NULL WHERE merged_into = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM live_pending WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            tx.execute(
                "DELETE FROM live_picks WHERE artifact_id = ?1",
                params![id.as_str()],
            )?;
            Ok(())
        })?;
        if let Err(e) = self.content.delete_artifact(id).await {
            tracing::warn!(
                artifact = id.as_str(),
                error = %e,
                "could not remove deleted artifact's files"
            );
        }
        Ok(())
    }

    /// Every row whose `artifacts.capabilities_json` or `versions.files_json`
    /// does not parse as JSON, including deleted artifacts, ordered by artifact
    /// ID then version. Reads the raw text, independent of the typed readers.
    pub fn corrupt_rows(&self) -> Result<Vec<CorruptRow>> {
        self.with_read(|c| {
            let mut out = Vec::new();
            let mut stmt = c.prepare("SELECT id, capabilities_json FROM artifacts ORDER BY id")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (artifact_id, text) = row?;
                if serde_json::from_str::<serde_json::Value>(&text).is_err() {
                    out.push(CorruptRow {
                        artifact_id,
                        version: None,
                        column: "capabilities_json",
                    });
                }
            }
            let mut stmt = c.prepare(
                "SELECT artifact_id, n, files_json FROM versions ORDER BY artifact_id, n",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (artifact_id, n, text) = row?;
                if serde_json::from_str::<BTreeMap<String, FileMeta>>(&text).is_err() {
                    out.push(CorruptRow {
                        artifact_id,
                        version: Some(n),
                        column: "files_json",
                    });
                }
            }
            out.sort_by(|a, b| (&a.artifact_id, a.version).cmp(&(&b.artifact_id, b.version)));
            Ok(out)
        })
    }

    /// Directories under any `artifacts/<id>/versions/` that no version row
    /// accounts for: `.tmp-*` staging directories, and numbered directories above
    /// the artifact's `current_version`. Sorted.
    ///
    /// # Errors
    /// Database errors, and I/O errors other than a missing directory.
    pub fn stray_version_dirs(&self) -> Result<Vec<PathBuf>> {
        let currents: Vec<(String, u32)> = self.with_read(|c| {
            let mut stmt = c.prepare("SELECT id, current_version FROM artifacts ORDER BY id")?;
            Ok(stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut out = Vec::new();
        for (id, current) in currents {
            let Ok(id) = ArtifactId::parse(&id) else {
                continue;
            };
            let versions = self.home.artifact_dir(&id).join("versions");
            for path in super::assets::read_dir_or_empty(&versions)? {
                if !path.is_dir() {
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let stray =
                    name.starts_with(".tmp-") || name.parse::<u32>().is_ok_and(|n| n > current);
                if stray {
                    out.push(path);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// IDs of live-looking artifact rows that never recorded a version (a
    /// creation that died before version 1), sorted. A followed remote
    /// artifact's mirror, which never has one, is not among them.
    ///
    /// # Errors
    /// Database errors only.
    pub fn zero_version_artifacts(&self) -> Result<Vec<String>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM artifacts WHERE current_version = 0 AND deleted_at IS NULL
                   AND remote_mirror = 0 ORDER BY id",
            )?;
            Ok(stmt
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Deletes the rows (and any files) of [`Store::zero_version_artifacts`].
    /// Returns how many artifacts were removed.
    ///
    /// # Errors
    /// Database errors, and I/O errors other than a missing directory.
    pub fn delete_zero_version_artifacts(&self) -> Result<usize> {
        self.block_on(self.delete_zero_version_artifacts_async())
    }

    /// [`Store::delete_zero_version_artifacts`], awaiting its content
    /// store. Each artifact's rows go under its content lock, so a version
    /// 1 being written meanwhile is either recorded first (and the
    /// artifact kept) or never recorded.
    pub async fn delete_zero_version_artifacts_async(&self) -> Result<usize> {
        let ids = self.zero_version_artifacts()?;
        let mut n = 0;
        for id in ids {
            if self.delete_zero_version_async(&id).await? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Deletes the artifacts with no version made more than `older_than`
    /// ago (by the store's clock): the rows a crash left between an
    /// artifact's row and its first version's transaction (a create, or
    /// ClaxBot's `artifacts.create`). A younger one may be a create under
    /// way, and is kept, as is a live page (`kind` `live`), which has no
    /// version until its first snapshot, and a followed remote artifact's
    /// mirror (`remote_mirror`), which never has one. A driver runs it when
    /// it starts.
    /// Returns how many it removed.
    ///
    /// # Errors
    /// The store's.
    pub async fn sweep_zero_version_artifacts(
        &self,
        older_than: chrono::Duration,
    ) -> Result<usize> {
        let before = clax_core::time::stamp(self.now_utc() - older_than);
        let ids: Vec<String> = self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM artifacts WHERE current_version = 0 AND deleted_at IS NULL
                   AND kind <> 'live' AND remote_mirror = 0 AND created_at < ?1 ORDER BY id",
            )?;
            Ok(stmt
                .query_map(params![before], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut n = 0;
        for id in ids {
            if self.delete_zero_version_async(&id).await? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Deletes artifact `id`'s rows (and any files) under its content lock
    /// while it has no version and is not deleted; whether it did.
    async fn delete_zero_version_async(&self, id: &str) -> Result<bool> {
        let aid = ArtifactId::parse(id).ok();
        let _lock = match &aid {
            Some(aid) => Some(self.lock_content(aid).await?),
            None => None,
        };
        let removed = self.with_tx(|tx| {
                let still: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM artifacts
                        WHERE id = ?1 AND current_version = 0 AND deleted_at IS NULL
                          AND remote_mirror = 0)",
                    params![id],
                    |r| r.get(0),
                )?;
                if !still {
                    return Ok(0);
                }
                // A raise naming it goes with it (spec §14).
                super::elevations::drop_artifact_in(self, tx, &AuditCtx::DAEMON, id)?;
                self.artifact_going_tx(tx, id)?;
                // Every row naming it: a live page's creation writes its
                // scope watches before its first version.
                for sql in [
                    "DELETE FROM page_authors WHERE kind = 'asset' AND id IN
                        (SELECT artifact_id || '/' || id FROM assets WHERE artifact_id = ?1)",
                    "DELETE FROM assets WHERE artifact_id = ?1",
                    "DELETE FROM versions WHERE artifact_id = ?1",
                    "DELETE FROM docs WHERE artifact_id = ?1",
                    "DELETE FROM doc_authors WHERE artifact_id = ?1",
                    "DELETE FROM leases WHERE artifact_id = ?1",
                    "DELETE FROM watches WHERE artifact_id = ?1",
                    "DELETE FROM live_pages WHERE artifact_id = ?1",
                    "DELETE FROM live_merged_pages WHERE artifact_id = ?1",
                    "UPDATE live_merged_pages SET merged_into = NULL WHERE merged_into = ?1",
                    "DELETE FROM live_pending WHERE artifact_id = ?1",
                    "DELETE FROM live_picks WHERE artifact_id = ?1",
                ] {
                    tx.execute(sql, params![id])?;
                }
                Ok(tx.execute(
                    "DELETE FROM artifacts WHERE id = ?1 AND current_version = 0 AND deleted_at IS NULL AND remote_mirror = 0",
                    params![id],
                )?)
            })?;
        if removed > 0
            && let Some(aid) = &aid
        {
            self.content.delete_artifact(aid).await?;
        }
        Ok(removed > 0)
    }

    /// Deletes the [`Store::corrupt_rows`] that belong to soft-deleted
    /// artifacts: a corrupt version row goes alone, a corrupt artifact row goes
    /// with its versions, assets, watches, documents, leases, threads, and the
    /// threads' comments and feedback. Rows of live artifacts are never touched.
    /// Returns how many corrupt rows were cleared.
    ///
    /// # Errors
    /// Database errors only.
    pub fn delete_corrupt_deleted_rows(&self) -> Result<usize> {
        let corrupt = self.corrupt_rows()?;
        self.with_tx(|tx| {
            let mut n = 0;
            for row in corrupt {
                // A missing artifact row means an earlier entry already removed it.
                let deleted: Option<bool> = tx
                    .query_row(
                        "SELECT deleted_at IS NOT NULL FROM artifacts WHERE id = ?1",
                        params![row.artifact_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if deleted != Some(true) {
                    continue;
                }
                match row.version {
                    Some(v) => {
                        tx.execute(
                            "DELETE FROM versions WHERE artifact_id = ?1 AND n = ?2",
                            params![row.artifact_id, v],
                        )?;
                    }
                    None => {
                        // Its soft delete dropped its raises; any left from
                        // before go now (spec §14).
                        super::elevations::drop_artifact_in(
                            self,
                            tx,
                            &AuditCtx::DAEMON,
                            &row.artifact_id,
                        )?;
                        self.artifact_going_tx(tx, &row.artifact_id)?;
                        self.artifact_threads_going_tx(tx, &row.artifact_id)?;
                        for sql in [
                            "DELETE FROM version_threads WHERE artifact_id = ?1",
                            "DELETE FROM version_threads WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM live_pending WHERE artifact_id = ?1
                                OR thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM live_picks WHERE artifact_id = ?1",
                            "DELETE FROM viewer_seen WHERE artifact_id = ?1",
                            "DELETE FROM viewer_threads WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM mentions WHERE comment_id IN (SELECT c.id FROM comments c JOIN threads t ON t.id = c.thread_id WHERE t.artifact_id = ?1)",
                            "DELETE FROM feedback WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            // A thread moved off the artifact keeps its
                            // send record, and so does its batch.
                            "DELETE FROM batch_threads WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM send_batches WHERE artifact_id = ?1
                                AND NOT EXISTS(SELECT 1 FROM batch_threads WHERE batch_id = send_batches.id)",
                            "DELETE FROM page_authors WHERE kind = 'comment' AND id IN
                                (SELECT c.id FROM comments c JOIN threads t ON t.id = c.thread_id WHERE t.artifact_id = ?1)",
                            "DELETE FROM page_authors WHERE kind = 'asset' AND id IN
                                (SELECT artifact_id || '/' || id FROM assets WHERE artifact_id = ?1)",
                            "DELETE FROM comments WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM thread_moves WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM bot_follow_ups WHERE thread_id IN (SELECT id FROM threads WHERE artifact_id = ?1)",
                            "DELETE FROM threads WHERE artifact_id = ?1",
                            "DELETE FROM watches WHERE artifact_id = ?1",
                            "DELETE FROM docs WHERE artifact_id = ?1",
                            "DELETE FROM doc_authors WHERE artifact_id = ?1",
                            "DELETE FROM leases WHERE artifact_id = ?1",
                            "DELETE FROM artifact_tags WHERE artifact_id = ?1",
                        ] {
                            tx.execute(sql, params![row.artifact_id])?;
                        }
                        for table in ["assets", "versions"] {
                            tx.execute(
                                &format!("DELETE FROM {table} WHERE artifact_id = ?1"),
                                params![row.artifact_id],
                            )?;
                        }
                        tx.execute(
                            "DELETE FROM artifacts WHERE id = ?1",
                            params![row.artifact_id],
                        )?;
                    }
                }
                n += 1;
            }
            Ok(n)
        })
    }

    #[doc(hidden)]
    pub fn insert_artifact_for_test(&self, title: &str, at: &str) -> ArtifactId {
        let id = ArtifactId::generate();
        self.with_tx(|c| {
            c.execute(
                "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version)
                 VALUES (?1, ?2, ?3, ?3, 1, ?4)",
                params![id.as_str(), title, at, LEGACY_CONTRACT],
            )?;
            Ok(())
        })
        .unwrap();
        id
    }

    /// Makes version `n` of `id` a version published before root
    /// contracts, which names none as no version written now does: its
    /// `clax.json` leaves the
    /// version's files (its bytes stay in the content store, unread), so
    /// the version is served legacy, and the artifact stores
    /// [`LEGACY_CONTRACT`]. For tests of what such versions do.
    #[doc(hidden)]
    pub fn make_legacy_for_test(&self, id: &ArtifactId, n: u32) {
        self.with_tx(|c| {
            c.execute(
                "UPDATE versions SET files_json = json_remove(files_json, '$.\"clax.json\"')
                 WHERE artifact_id = ?1 AND n = ?2",
                params![id.as_str(), n],
            )?;
            c.execute(
                "UPDATE artifacts SET contract_version = ?2 WHERE id = ?1",
                params![id.as_str(), LEGACY_CONTRACT],
            )?;
            Ok(())
        })
        .unwrap();
    }

    /// Makes version `n` of `id`, the current one, hold `bytes` as its
    /// `clax.json`, written as is: a version published before root
    /// contracts may hold one that names no `contract` (or is no manifest
    /// at all), as no version written now does. The artifact stores
    /// [`LEGACY_CONTRACT`]. For tests of what such versions do.
    #[doc(hidden)]
    pub async fn rewrite_manifest_for_test(&self, id: &ArtifactId, n: u32, bytes: &[u8]) {
        let manifest = clax_core::manifest::MANIFEST_PATH;
        let mut v = self.get_version(id, n).unwrap().unwrap();
        let mut held = Vec::new();
        for (path, meta) in &v.files {
            let content = match path.as_str() {
                p if p == manifest => bytes.to_vec(),
                _ => self.content.read_file(id, n, path).await.unwrap().unwrap(),
            };
            held.push((path.clone(), content, meta.content_type.clone()));
        }
        self.content.remove_version(id, n).await.unwrap();
        let put = held
            .iter()
            .map(|(path, bytes, ct)| NewFile {
                path,
                bytes,
                content_type: ct,
            })
            .collect();
        let write = VersionWrite {
            carry: Vec::new(),
            put,
            meta: VersionMeta::default(),
        };
        self.content.write_version(id, n, &write).await.unwrap();
        let meta = v.files.get_mut(manifest).unwrap();
        meta.size = bytes.len() as u64;
        meta.sha256 = Some(sha256_hex(bytes));
        let files_json = serde_json::to_string(&v.files).expect("serialisable map");
        self.with_tx(|c| {
            c.execute(
                "UPDATE versions SET files_json = ?3 WHERE artifact_id = ?1 AND n = ?2",
                params![id.as_str(), n, files_json],
            )?;
            c.execute(
                "UPDATE artifacts SET contract_version = ?2 WHERE id = ?1",
                params![id.as_str(), LEGACY_CONTRACT],
            )?;
            Ok(())
        })
        .unwrap();
    }
}

/// The root contract to store for a new artifact's row before its first
/// version: `declared` as an artifact stores it
/// ([`clax_core::contract::stamp`]: [`LEGACY_CONTRACT`] for none; the
/// version then stores its own).
pub(super) fn stored_contract(declared: Option<clax_core::contract::Version>) -> String {
    clax_core::contract::stamp(declared)
}

/// Rejects path sets where one path is a `/`-prefix of another (a file and a
/// directory of the same name) or two paths are equal under ASCII case folding.
pub(super) fn check_collisions<'a>(paths: impl Iterator<Item = &'a String>) -> Result<()> {
    let folded: Vec<String> = paths.map(|p| p.to_ascii_lowercase()).collect();
    let set: std::collections::HashSet<&str> = folded.iter().map(String::as_str).collect();
    if set.len() != folded.len() {
        return Err(CoreError::invalid(
            "invalid_path",
            "two paths differ only by letter case",
        ));
    }
    for p in &folded {
        for (i, _) in p.match_indices('/') {
            if set.contains(&p[..i]) {
                return Err(CoreError::invalid(
                    "invalid_path",
                    format!("'{}' is both a file and a directory", &p[..i]),
                ));
            }
        }
    }
    Ok(())
}

/// Whether paths `a` and `b` cannot both be in a version: equal under ASCII
/// case folding, or one a directory of the other ([`check_collisions`]).
pub(super) fn collide(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a == b || b.starts_with(&format!("{a}/")) || a.starts_with(&format!("{b}/"))
}

/// How a new version's content comes to be.
#[derive(Clone, Copy, Debug)]
pub(super) enum VersionStep<'a> {
    /// Written from the publish, through [`clax_core::content::ContentStore::write_version`].
    Write,
    /// Pushed commit `.0`, made the version as it is
    /// ([`clax_core::content::ContentStore::tag_pushed`]).
    Adopt(&'a str),
    /// A restore of version `from`: written as [`VersionStep::Write`] is,
    /// from a publish that puts every file of `from`. Its `version.publish`
    /// record's `carried` is `unchanged` (the paths whose bytes equal the
    /// previous version's) and it adds `restored_from`. `root` is `from`'s
    /// root contract (its `clax.json`'s; `None`, legacy, when it names
    /// none): the root in force for the version, and the artifact's stored
    /// root after it.
    Restore {
        from: u32,
        unchanged: &'a [String],
        root: Option<clax_core::contract::Version>,
    },
    /// Candidate `id` accepted (`crate::candidates`): written as
    /// [`VersionStep::Write`] is, from its branch's files; the version's
    /// transaction marks the candidate published, and its `version.publish`
    /// record names it (`candidate`). Its files were given their root
    /// contract when it was proposed ([`Store::contract_of_step`]), so it
    /// writes none: a candidate that `restored` a version is served, and
    /// stored, under the root its restored `clax.json` names (legacy when
    /// none) as [`VersionStep::Restore`] is; any other under the root its
    /// files were given, as [`VersionStep::Write`]'s are.
    Candidate { id: &'a str, restored: bool },
}

/// What [`Store::contract_of_step`] makes of a version's publish.
pub(super) struct Contracted {
    /// The publish with its root contract written into its `clax.json`
    /// ([`Store::with_root`]); `None` when that changes nothing.
    pub(super) publish: Option<ValidatedPublish>,
    /// The root the artifact stores after the version (its wire form);
    /// `None` keeps the stored one.
    pub(super) stored_root: Option<String>,
}

/// The paths of `prev` a new version made from `p` carries: every one `p`
/// does not name, but `index.html`, which a publish always gives, unless
/// `adopt` (a pushed commit, which carries it like any other file); and
/// none withheld from `p`'s publisher that collides with a path it puts.
pub(super) fn carried_of<'a>(
    prev: &'a BTreeMap<String, FileMeta>,
    p: &ValidatedPublish,
    adopt: bool,
) -> Vec<&'a String> {
    prev.keys()
        .filter(|path| (adopt || *path != INDEX) && !p.files.contains_key(*path))
        .filter(|path| !(p.hidden.contains(*path) && put_paths(p).any(|q| collide(path, q))))
        .collect()
}

/// Paths that `p` writes (its `Put` entries).
pub(super) fn put_paths(p: &ValidatedPublish) -> impl Iterator<Item = &String> {
    p.files
        .iter()
        .filter(|(_, c)| matches!(c, FileChange::Put(_)))
        .map(|(k, _)| k)
}

/// The error for a write of version `n` of `id` that failed with `e`
/// while the artifact is still at `n - 1`: `version_present` when content
/// no row records already holds `n` (or a newer version) and no step of the
/// store's may remove it (content another process wrote, or a mark the
/// store never gave), which a retry does not change; `e` otherwise.
fn version_present(id: &ArtifactId, n: u32, e: CoreError) -> CoreError {
    match &e {
        CoreError::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists => CoreError::invalid(
            "version_present",
            format!(
                "version {n} of {id} holds content no version records, so it cannot be written; `clax doctor` lists it"
            ),
        ),
        _ => e,
    }
}

/// Reads a version row; the inner result is `Corrupt` when `files_json` is malformed.
pub(super) fn row_to_version(r: &Row<'_>) -> rusqlite::Result<Result<Version>> {
    let artifact_id: String = r.get("artifact_id")?;
    let n: u32 = r.get("n")?;
    let files = match json_column(r, "files_json", &artifact_id, Some(n))? {
        Ok(f) => f,
        Err(e) => return Ok(Err(e)),
    };
    let file_authors = match r.get::<_, Option<String>>("file_authors_json")? {
        None => None,
        Some(_) => match json_column(r, "file_authors_json", &artifact_id, Some(n))? {
            Ok(f) => Some(f),
            Err(e) => return Ok(Err(e)),
        },
    };
    Ok(Ok(Version {
        artifact_id,
        n,
        label: r.get("label")?,
        created_at: r.get("created_at")?,
        session_id: r.get("session_id")?,
        files,
        note: r.get("note")?,
        addresses: Vec::new(),
        agent: r.get("agent")?,
        agent_harness: r.get("agent_harness")?,
        agent_name: r.get("agent_name")?,
        content_sha256: r.get("content_sha256")?,
        authors: VersionAuthors {
            person: r.get("person")?,
            by_page: r.get::<_, i64>("by_page")? != 0,
            files: file_authors,
        },
    }))
}

pub(super) const SELECT_VERSION: &str =
    "SELECT artifact_id, n, label, created_at, session_id, files_json, note, content_sha256,
        person, by_page, file_authors_json,
        (SELECT agent_handle FROM sessions s WHERE s.id = versions.session_id) AS agent,
        (SELECT harness FROM sessions s WHERE s.id = versions.session_id) AS agent_harness,
        (SELECT name FROM sessions s WHERE s.id = versions.session_id) AS agent_name
     FROM versions";

/// Author tokens, each once in first-seen order.
pub(super) fn tokens(authors: impl IntoIterator<Item = Author>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in authors {
        if let Some(t) = a.token()
            && !out.iter().any(|o| o == t)
        {
            out.push(t.to_string());
        }
    }
    out
}

/// Whether every list of `map` names the owner alone (stored as NULL).
pub(super) fn owners_alone(map: &BTreeMap<String, Vec<Option<String>>>) -> bool {
    map.values()
        .all(|a| a.iter().all(|t| t.is_none() || t.as_deref() == Some(OWNER)))
}

/// The authors of every file of `v` (spec §8.2, M11): what a page running
/// `v` holds, so what its writes carry.
fn every_file_author(v: &Version) -> Vec<String> {
    tokens(
        v.files
            .keys()
            .flat_map(|path| file_authors(&v.authors, path)),
    )
}

/// The page authors of artifact `aid` now (spec §8.2, M11): every author
/// of every file of its current version, as tokens (`*owner` for the
/// owner), the owner's alone when it has no version. A page's write
/// (a comment, a document, an upload, its own publish) carries all of them.
pub(crate) fn page_authors_in(c: &rusqlite::Connection, aid: &str) -> Result<Vec<String>> {
    let v = c
        .prepare_cached(&format!(
            "{SELECT_VERSION} WHERE artifact_id = ?1
               AND n = (SELECT current_version FROM artifacts WHERE id = ?1)"
        ))?
        .query_row(params![aid], row_to_version)
        .optional()?
        .transpose()?;
    Ok(match v {
        Some(v) => every_file_author(&v),
        None => vec![OWNER.to_string()],
    })
}

/// The authorship of version `expected + 1` of `aid`, published by `p`
/// from `session_id` with `files`, and the authors of what it writes: its
/// publisher (`p.person`, else the session's person) and, for a page's
/// publish, every author of the previous version's files (the page that
/// published it). A file `p` writes has those authors; a file carried
/// forward keeps the previous version's authors of it. `files` is `None`
/// when every file is the owner's alone.
fn version_authors(
    tx: &rusqlite::Transaction<'_>,
    aid: &str,
    expected: u32,
    p: &ValidatedPublish,
    session_id: Option<&str>,
    files: &BTreeMap<String, FileMeta>,
) -> Result<(VersionAuthors, Vec<String>)> {
    let person: Option<String> = match &p.person {
        Some(person) => Some(person.clone()),
        None => tx
            .query_row(
                "SELECT person FROM sessions WHERE id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten(),
    };
    let prev = if expected == 0 {
        None
    } else {
        tx.query_row(
            &format!("{SELECT_VERSION} WHERE artifact_id = ?1 AND n = ?2"),
            params![aid, expected],
            row_to_version,
        )
        .optional()?
        .transpose()?
    };
    let mut written = tokens([Author::of_token(person.as_deref())]);
    if p.by_page {
        for t in prev.as_ref().map(every_file_author).unwrap_or_default() {
            if !written.contains(&t) {
                written.push(t);
            }
        }
    }
    let mut map: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for path in files.keys() {
        let carried = !matches!(p.files.get(path), Some(FileChange::Put(_)));
        let authors = match (&prev, carried) {
            (Some(v), true) => tokens(file_authors(&v.authors, path)),
            _ => written.clone(),
        };
        map.insert(path.clone(), authors.into_iter().map(Some).collect());
    }
    let alone = owners_alone(&map);
    Ok((
        VersionAuthors {
            person,
            by_page: p.by_page,
            files: (!alone).then_some(map),
        },
        written,
    ))
}

/// `current`'s text authors with each field of [`ARTIFACT_TEXT_FIELDS`] in `set`
/// now `authors`'s, as stored: `None` when every field is the owner's
/// alone and the creator (`creator`) is the owner.
fn text_authors(
    current: Option<BTreeMap<String, Vec<Option<String>>>>,
    creator: Option<&str>,
    set: &[&str],
    authors: &[String],
) -> Option<String> {
    let mut map = current.unwrap_or_default();
    for f in set {
        map.insert(
            (*f).to_string(),
            authors.iter().cloned().map(Some).collect(),
        );
    }
    let creator_owner = matches!(Author::of_token(creator), Author::Owner);
    if creator_owner && owners_alone(&map) {
        None
    } else {
        // A field it does not list is the creator's: list every field, so
        // the stored map stands alone.
        for f in ARTIFACT_TEXT_FIELDS {
            map.entry(f.to_string())
                .or_insert_with(|| vec![Some(creator.unwrap_or(OWNER).to_string())]);
        }
        Some(serde_json::to_string(&map).expect("serialisable map"))
    }
}

/// The title `p` gives the artifact as its own: a non-blank one.
fn own_title(p: &ValidatedPublish) -> Option<&str> {
    p.title.as_deref().filter(|t| !t.trim().is_empty())
}

/// The text fields `p` sets (all of them for version 1, which makes them).
fn fields_set(p: &ValidatedPublish, first: bool) -> Vec<&'static str> {
    if first {
        return ARTIFACT_TEXT_FIELDS.to_vec();
    }
    let given = [
        p.title.is_some(),
        p.description.is_some(),
        p.icon.is_some(),
        p.capabilities.is_some(),
    ];
    ARTIFACT_TEXT_FIELDS
        .into_iter()
        .zip(given)
        .filter_map(|(f, g)| g.then_some(f))
        .collect()
}

/// Version `n` of `id`'s stored declaration; `NotFound` when the artifact
/// is missing or deleted or has no version `n`, `None` when it is not known.
fn recorded_declaration(c: &rusqlite::Connection, id: &str, n: u32) -> Result<Option<String>> {
    c.query_row(
        "SELECT v.capabilities_json FROM versions v JOIN artifacts a ON a.id = v.artifact_id
         WHERE v.artifact_id = ?1 AND v.n = ?2 AND a.deleted_at IS NULL",
        params![id, n],
        |r| r.get(0),
    )
    .optional()?
    .ok_or(CoreError::NotFound)
}

fn parse_declaration(raw: &str, id: &str, n: u32) -> Result<serde_json::Value> {
    serde_json::from_str(raw).map_err(|_| CoreError::Corrupt {
        artifact_id: id.to_string(),
        column: "capabilities_json",
        version: Some(n),
    })
}

/// [`Store::version_capabilities`] on `c`.
pub(crate) fn version_capabilities_in(
    c: &rusqlite::Connection,
    id: &str,
    n: u32,
) -> Result<serde_json::Value> {
    match recorded_declaration(c, id, n)? {
        Some(raw) => parse_declaration(&raw, id, n),
        None => super::docs::caps_in(c, &ArtifactId::parse(id).map_err(|_| CoreError::NotFound)?),
    }
}

impl Store {
    /// Creates an artifact and writes its version 1. `p.files` are all stored;
    /// nothing is carried forward. The artifact is invisible until version 1 is
    /// recorded. `session_id` becomes the artifact's `owner_session_id` and the
    /// version's `session_id`. Version 1's transaction records, under `ctx`,
    /// `artifact.create` and then `version.publish`.
    pub fn create_artifact(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.block_on(self.create_artifact_async(ctx, p, session_id))
    }

    /// [`Store::create_artifact`], awaiting its content store.
    pub async fn create_artifact_async(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.create_artifact_then_async(ctx, &ArtifactId::generate(), p, session_id, |_, _| Ok(()))
            .await
            .map(|(a, v, ())| (a, v))
    }

    /// [`Store::create_artifact_async`] with the Comments switch set to
    /// `comments` in version 1's transaction, so the artifact is never
    /// live with any other value (an app's first publish makes it with
    /// comments off).
    pub async fn create_artifact_with_comments_async(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
        comments: bool,
    ) -> Result<(Artifact, Version)> {
        self.create_artifact_forked_from_async(ctx, p, session_id, comments, None)
            .await
    }

    /// [`Store::create_artifact_with_comments_async`] that also records
    /// the new artifact as made from `forked_from`'s current version, read
    /// in version 1's transaction. `NotFound` when `forked_from` is no
    /// live artifact (deleted, or never here); nothing is made then.
    pub async fn create_artifact_forked_from_async(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
        comments: bool,
        forked_from: Option<&ArtifactId>,
    ) -> Result<(Artifact, Version)> {
        let id = ArtifactId::generate();
        let from = forked_from.map(|f| f.as_str().to_string());
        self.create_artifact_then_async(ctx, &id, p, session_id, |tx, _| {
            tx.execute(
                "UPDATE artifacts SET comments = ?2 WHERE id = ?1",
                params![id.as_str(), comments],
            )?;
            if let Some(from) = &from {
                let n: Option<u32> = tx
                    .query_row(
                        "SELECT current_version FROM artifacts
                         WHERE id = ?1 AND deleted_at IS NULL AND current_version > 0",
                        params![from],
                        |r| r.get(0),
                    )
                    .optional()?;
                let n = n.ok_or(CoreError::NotFound)?;
                tx.execute(
                    "UPDATE artifacts SET forked_from_id = ?2, forked_from_version = ?3
                     WHERE id = ?1",
                    params![id.as_str(), from, n],
                )?;
            }
            Ok(())
        })
        .await
        .map(|(a, v, ())| (a, v))
    }

    /// [`Store::create_artifact_with_comments_async`], blocking on its
    /// content store.
    pub fn create_artifact_with_comments(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
        comments: bool,
    ) -> Result<(Artifact, Version)> {
        self.block_on(self.create_artifact_with_comments_async(ctx, p, session_id, comments))
    }

    /// [`Store::create_artifact_async`] of artifact `id` (a fresh ID, or
    /// the one a job step's earlier attempt wrote, whose zero-version row
    /// and marked version 1 are replaced), running `then` in version 1's
    /// transaction as
    /// [`Store::write_version_then`] does. When version 1 does not land
    /// (`then` refused it among other causes), the zero-version row goes
    /// too.
    pub(crate) async fn create_artifact_then_async<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        self.create_artifact_quota_async(ctx, id, p, session_id, true, then)
            .await
    }

    /// [`Store::create_artifact_then_async`], checking the member's
    /// artifact cap only when `capped`: the seeded quickstart is made
    /// without counting against it ([`Store::check_quota_in`] does not
    /// count it either).
    pub(crate) async fn create_artifact_quota_async<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        capped: bool,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        let id = id.clone();
        let now = self.now();
        // Without a title of its own the artifact is untitled: version 1's
        // write gives it its page's `<title>` to show, if the page has one
        // ([`Store::shown_title_of`]).
        let own = p.title.clone().filter(|t| !t.trim().is_empty());
        let untitled = own.is_none();
        let title = own.unwrap_or_else(|| clax_core::publish::UNTITLED.to_string());
        let caps = p.capabilities.clone().unwrap_or(serde_json::json!({}));
        let contract = stored_contract(p.contract);
        // Reject before inserting, so a failed publish leaves no zero-version row.
        check_collisions(put_paths(&p))?;
        if let Some(tid) = p.addresses.first() {
            return Err(CoreError::invalid(
                "unknown_thread",
                format!("{tid} is not a thread of the new artifact"),
            ));
        }
        let creator = match &p.person {
            Some(person) => Some(person.clone()),
            None => match session_id {
                Some(sid) => self.get_session(sid)?.and_then(|s| s.person),
                None => None,
            },
        };
        if capped {
            self.check_quota(creator.as_deref())?;
        }
        #[cfg(test)]
        self.point("artifact.create.insert");
        self.with_tx(|tx| {
            // A zero-version row of `id` is an earlier attempt's whose
            // process died before version 1 (a job step's resume writes the
            // ID its first attempt did): it is replaced.
            tx.execute(
                "DELETE FROM artifacts WHERE id = ?1 AND current_version = 0",
                params![id.as_str()],
            )?;
            if capped {
                self.check_quota_in(tx, creator.as_deref())?;
            }
            tx.execute(
                "INSERT INTO artifacts (id, title, description, icon, created_at, updated_at, current_version,
                    pinned, capabilities_json, contract_version, owner_session_id, person, untitled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0, 0, ?6, ?7, ?8,
                         COALESCE(?9, (SELECT person FROM sessions WHERE id = ?8)), ?10)",
                params![id.as_str(), title, p.description, p.icon, now, caps.to_string(), contract, session_id, p.person, untitled],
            )?;
            Ok(())
        })?;
        let written = self
            .write_version_then_async(ctx, &id, 0, &p, &BTreeMap::new(), session_id, |tx, n| {
                self.record_key_in(tx, &p, &id, n)?;
                then(tx, n)
            })
            .await;
        if written.is_err()
            && let Err(e) = self.delete_zero_version_async(id.as_str()).await
        {
            // Left for `clax doctor --fix` (Store::delete_zero_version_artifacts).
            tracing::warn!(
                artifact = id.as_str(),
                error = %e,
                "could not remove an artifact whose first version failed"
            );
        }
        written
    }

    /// [`Store::create_artifact_async`] journaled as `entry` (ClaxBot's
    /// `artifacts.create`): the journal's answer when it holds `entry`'s
    /// key, creating nothing; else the artifact, its first version and the
    /// entry, `{id}`, recorded with the version's transaction. When that
    /// transaction fails (the guard, the journal) the artifact row made
    /// before it is removed, as for any first version that fails.
    ///
    /// # Errors
    /// [`Store::create_artifact_async`]'s; `key_reused`; the guard's.
    pub async fn create_artifact_journaled(
        &self,
        ctx: &AuditCtx,
        p: ValidatedPublish,
        session_id: Option<&str>,
        entry: &super::bot_runs::CallEntry,
        guard: super::bot_runs::Guard<'_>,
    ) -> Result<super::bot_runs::Journaled> {
        if let Some(prev) = self.journaled(entry)? {
            return Ok(prev);
        }
        let id = ArtifactId::generate();
        let (_, _, journaled) = self
            .create_artifact_then_async(ctx, &id, p, session_id, |tx, _| {
                guard(&super::bot_runs::Tx(tx))?;
                self.journal_in(tx, entry, serde_json::json!({"id": id.as_str()}))
            })
            .await?;
        Ok(journaled)
    }

    /// Records `p`'s idempotency key, when it names one, as having made
    /// version `n` of `id`, in `tx`: the version's transaction.
    pub(super) fn record_key_in(
        &self,
        tx: &rusqlite::Transaction<'_>,
        p: &ValidatedPublish,
        id: &ArtifactId,
        n: u32,
    ) -> Result<()> {
        match &p.publish_key {
            Some(key) => {
                super::remotes::record_publish_key_in(tx, key, id.as_str(), n, &self.now())
            }
            None => Ok(()),
        }
    }

    /// Publishes the next version of an existing artifact. `p.if_version` must
    /// equal the current version (`Conflict` otherwise, `if_version_required`
    /// when absent). Files of the previous version not named in `p.files` are
    /// carried forward; `Remove` entries drop a path; `index.html` is always
    /// taken from `p`. `Corrupt` when the artifact or its current version has a
    /// malformed JSON column. `session_id` is recorded on the new version,
    /// and the version as `version.publish` under `ctx`.
    pub fn publish_version(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.block_on(self.publish_version_async(ctx, id, p, session_id))
    }

    /// [`Store::publish_version`], awaiting its content store.
    pub async fn publish_version_async(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.publish_version_then_async(ctx, id, p, session_id, |_, _| Ok(()))
            .await
            .map(|(a, v, ())| (a, v))
    }

    /// [`Store::publish_version_async`], running `then` in the version's
    /// transaction as [`Store::write_version_then`] does.
    pub(crate) async fn publish_version_then_async<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        let current = self.get_artifact(id)?.ok_or(CoreError::NotFound)?;
        for path in put_paths(&p) {
            clax_core::publish::check_path_for(path, current.legacy_paths)?;
        }
        let Some(expected) = p.if_version else {
            return Err(CoreError::invalid(
                "if_version_required",
                "if_version is required when updating an artifact",
            ));
        };
        if expected != current.current_version {
            return Err(CoreError::Conflict {
                current: current.current_version,
            });
        }
        let prev = self
            .get_version(id, current.current_version)?
            .map(|v| v.files)
            .unwrap_or_default();
        self.write_version_then_async(
            ctx,
            id,
            current.current_version,
            &p,
            &prev,
            session_id,
            |tx, n| {
                self.record_key_in(tx, &p, id, n)?;
                then(tx, n)
            },
        )
        .await
    }

    /// Republishes version `n`'s files, `index.html` included, as the next
    /// version of `id`, labelled `Restored v<n>` with the note `Restored
    /// version <n>`. `if_version` must equal the current version (`Conflict`
    /// otherwise, checked again inside the version's transaction). Each file
    /// keeps version `n`'s bytes, content type and hash, so the new version's
    /// `content_sha256` equals `n`'s; files of the current version that `n`
    /// lacks are not carried. Title, description and icon stay as they are,
    /// and the capabilities become the declaration version `n` was
    /// published under ([`Store::version_capabilities`]; the current one
    /// stays when `n`'s is not known), and documents are not touched. `session_id` is recorded
    /// on the new version, and the version as `version.publish` under `ctx`
    /// with `restored_from: n`; its `carried` names only the files (other
    /// than `index.html`) whose bytes equal the previous version's.
    ///
    /// # Errors
    /// `NotFound` for an unknown artifact or version `n`; `Corrupt` when
    /// version `n`'s `files_json` is malformed.
    pub fn restore_version(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        n: u32,
        if_version: u32,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.block_on(self.restore_version_async(ctx, id, n, if_version, session_id))
    }

    /// The capability declaration version `n` of `id` was published under,
    /// or the artifact's current one when it is not known (a version made
    /// before versions kept theirs, other than the then-current one).
    ///
    /// # Errors
    /// `NotFound` for an unknown or deleted artifact or version `n`;
    /// `Corrupt` when a stored declaration is malformed.
    pub fn version_capabilities(&self, id: &str, n: u32) -> Result<serde_json::Value> {
        self.with_read(|c| version_capabilities_in(c, id, n))
    }

    /// Version `n`'s own recorded declaration, `None` when it is not known.
    fn recorded_version_capabilities(
        &self,
        id: &ArtifactId,
        n: u32,
    ) -> Result<Option<serde_json::Value>> {
        let raw = self.with_read(|c| recorded_declaration(c, id.as_str(), n))?;
        raw.map(|raw| parse_declaration(&raw, id.as_str(), n))
            .transpose()
    }

    /// [`Store::restore_version`], awaiting its content store. Version
    /// `n`'s files are read from the content store and written again as
    /// the new version's, so nothing of the current version is carried.
    pub async fn restore_version_async(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        n: u32,
        if_version: u32,
        session_id: Option<&str>,
    ) -> Result<(Artifact, Version)> {
        self.restore_version_declaring_async(
            ctx,
            id,
            n,
            if_version,
            session_id,
            RestoreDeclaration::default(),
        )
        .await
    }

    /// [`Store::restore_version_async`] that also sets `declaration`'s
    /// title, icon and capabilities (a full set) in the same version, and
    /// labels and notes it with `declaration`'s label and note when it has
    /// them; its capabilities are written as the version's `clax.json`
    /// ([`clax_core::manifest::render`]), in place of version `n`'s. The
    /// caller validates `declaration` ([`RestoreDeclaration::validated`]);
    /// the restored files are never checked, as history.
    pub async fn restore_version_declaring_async(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        n: u32,
        if_version: u32,
        session_id: Option<&str>,
        declaration: RestoreDeclaration,
    ) -> Result<(Artifact, Version)> {
        let (p, unchanged, root) = self.restore_publish(id, n, if_version, declaration).await?;
        self.write_version_step_async(
            ctx,
            id,
            if_version,
            &p,
            &BTreeMap::new(),
            session_id,
            VersionStep::Restore {
                from: n,
                unchanged: &unchanged,
                root,
            },
            |_, _| Ok(()),
        )
        .await
        .map(|(a, v, ())| (a, v))
    }

    /// The publish that restores version `n` of `id` over `if_version`
    /// with `declaration` ([`Store::restore_version_declaring_async`]): it
    /// puts every file of the new version, read from version `n`; and the
    /// paths, other than `index.html` and a rewritten `clax.json`, whose
    /// bytes equal version `if_version`'s (the restore's `carried`); and
    /// version `n`'s root contract, the one the restore is served under
    /// ([`VersionStep::Restore`]'s `root`).
    ///
    /// # Errors
    /// `Conflict` when `if_version` is not the current version;
    /// `NotFound` for an unknown artifact or version `n`; the content
    /// store's.
    pub(super) async fn restore_publish(
        &self,
        id: &ArtifactId,
        n: u32,
        if_version: u32,
        declaration: RestoreDeclaration,
    ) -> Result<(
        ValidatedPublish,
        Vec<String>,
        Option<clax_core::contract::Version>,
    )> {
        let current = self.get_artifact(id)?.ok_or(CoreError::NotFound)?;
        if if_version != current.current_version {
            return Err(CoreError::Conflict {
                current: current.current_version,
            });
        }
        let source = self.get_version(id, n)?.ok_or(CoreError::NotFound)?;
        let mut files = BTreeMap::new();
        for (path, meta) in &source.files {
            let bytes = self
                .content
                .read_file(id, n, path)
                .await?
                .ok_or_else(|| clax_core::content::missing(id, n, path))?;
            files.insert(
                path.clone(),
                FileChange::Put(DecodedFile {
                    bytes,
                    content_type: meta.content_type.clone(),
                }),
            );
        }
        // The restored version is served under version `n`'s own root, the
        // one its `clax.json` names (none: legacy), which becomes the
        // stored root.
        let manifest = clax_core::manifest::MANIFEST_PATH;
        let restored = match files.get(manifest) {
            Some(FileChange::Put(f)) => clax_core::manifest::parse(&f.bytes).ok(),
            _ => None,
        };
        let root = match files.get(manifest) {
            Some(FileChange::Put(f)) => clax_core::manifest::root_of(&f.bytes),
            _ => None,
        };
        // A declaration given with the restore is written as its
        // `clax.json`, as a publish's `capabilities` is, so the file and
        // the declaration agree.
        if let Some(caps) = &declaration.capabilities {
            files.insert(
                manifest.to_string(),
                FileChange::Put(DecodedFile {
                    bytes: clax_core::manifest::render(&clax_core::manifest::Manifest {
                        contract: root,
                        capabilities: caps.clone(),
                        // The packs the restored file names stay named.
                        packs: restored.and_then(|m| m.packs),
                    }),
                    content_type: clax_core::publish::content_type_for(manifest),
                }),
            );
        }
        let rewritten = declaration.capabilities.is_some();
        let p = ValidatedPublish {
            title: declaration.title,
            description: None,
            icon: declaration.icon,
            label: Some(
                declaration
                    .label
                    .unwrap_or_else(|| format!("Restored v{n}")),
            ),
            if_version: Some(if_version),
            capabilities: match declaration.capabilities {
                Some(c) => Some(c),
                None => self.recorded_version_capabilities(id, n)?,
            },
            contract: None,
            files,
            rendered_manifest: false,
            warnings: Vec::new(),
            note: Some(
                declaration
                    .note
                    .unwrap_or_else(|| format!("Restored version {n}")),
            ),
            note_truncated: false,
            addresses: Vec::new(),
            working_threads: Vec::new(),
            person: None,
            by_page: false,
            hidden: Vec::new(),
            step: None,
            publish_key: None,
        };
        let previous = self
            .get_version(id, if_version)?
            .map(|v| v.files)
            .unwrap_or_default();
        let unchanged: Vec<String> = source
            .files
            .iter()
            .filter(|(path, meta)| {
                *path != INDEX
                    && !(rewritten && *path == manifest)
                    && meta.sha256.is_some()
                    && previous.get(*path).map(|m| &m.sha256) == Some(&meta.sha256)
            })
            .map(|(path, _)| path.clone())
            .collect();
        Ok((p, unchanged, root))
    }

    /// [`Store::publish_version_async`] journaled as `entry` in the
    /// version's own transaction (ClaxBot's `draft.publish`): the journal's
    /// answer when it holds `entry`'s key, publishing nothing; else the
    /// version and its entry, `{version}`, together.
    ///
    /// # Errors
    /// [`Store::publish_version_async`]'s; `key_reused`.
    pub async fn publish_version_journaled(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        p: ValidatedPublish,
        session_id: Option<&str>,
        entry: &super::bot_runs::CallEntry,
        guard: super::bot_runs::Guard<'_>,
    ) -> Result<super::bot_runs::Journaled> {
        if let Some(prev) = self.journaled(entry)? {
            return Ok(prev);
        }
        let current = self.get_artifact(id)?.ok_or(CoreError::NotFound)?;
        let Some(expected) = p.if_version else {
            return Err(CoreError::invalid(
                "if_version_required",
                "if_version is required when updating an artifact",
            ));
        };
        if expected != current.current_version {
            return Err(CoreError::Conflict {
                current: current.current_version,
            });
        }
        let prev = self
            .get_version(id, current.current_version)?
            .map(|v| v.files)
            .unwrap_or_default();
        self.write_version_then_async(
            ctx,
            id,
            current.current_version,
            &p,
            &prev,
            session_id,
            |tx, n| {
                guard(&super::bot_runs::Tx(tx))?;
                self.record_key_in(tx, &p, id, n)?;
                self.journal_in(tx, entry, serde_json::json!({"version": n}))
            },
        )
        .await
        .map(|(_, _, j)| j)
    }

    /// Writes version `expected + 1`, carrying forward `prev` entries not
    /// named in `p.files`, then, in one transaction, re-checks that the
    /// artifact is still at `expected` (`Conflict` otherwise), records the
    /// version and bumps the artifact.
    ///
    /// The content is written first, through the content store and under
    /// the artifact's content lock, once the artifact is seen at `expected`;
    /// the transaction follows, and when it fails the content written is
    /// removed (see the content module's Ordering). A failed content write
    /// while the artifact has moved past `expected` is `Conflict`.
    ///
    /// Each written file's SHA-256 is recorded in its metadata; a carried
    /// file keeps `prev`'s hash (or, when `prev` has none, its stored bytes
    /// are hashed). The version's `content_sha256` is the hash of that
    /// manifest ([`content_manifest_sha256`]).
    ///
    /// The transaction records the version under `ctx`: `version.publish`,
    /// or `live.snapshot` on a live page; version 1 of an artifact that is
    /// not a live page (whose creation is recorded when the page is made)
    /// is preceded by `artifact.create`.
    ///
    /// `then` runs in the version's transaction once the version row, its
    /// links and the artifact's row are written, with the new version's
    /// number; an error from `then` rolls the version back.
    #[cfg(test)]
    #[warn(clippy::disallowed_methods)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_version_then<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        session_id: Option<&str>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        self.block_on(self.write_version_then_async(ctx, id, expected, p, prev, session_id, then))
    }

    /// [`Store::write_version_then`], awaiting its content store.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write_version_then_async<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        session_id: Option<&str>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        self.write_version_step_async(
            ctx,
            id,
            expected,
            p,
            prev,
            session_id,
            VersionStep::Write,
            then,
        )
        .await
    }

    /// [`Store::write_version_then_async`], with `step` saying how the
    /// version is written and recorded ([`VersionStep::Write`] or
    /// [`VersionStep::Restore`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write_version_step_async<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        session_id: Option<&str>,
        step: VersionStep<'_>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        // Refused before waiting for the lock.
        check_collisions(carried_of(prev, p, false).into_iter().chain(put_paths(p)))?;
        let _lock = self.lock_content(id).await?;
        if expected > 0 && self.current_version_of(id)? == Some(expected) {
            // First, so that commits pushed beside a stray step version
            // (main moved off it by a push that was not a fast forward),
            // which cannot take its number while it is there, are recorded
            // below.
            self.clear_stray_locked(id, expected + 1, p.step.as_deref())
                .await?;
        }
        if expected > 0 {
            // Commits pushed since `expected` become versions first, so a
            // push never blocks a publish and a publish that did not see
            // them is a conflict (the content module's Pushes). One whose
            // pusher may not publish leaves main where no write follows.
            match self
                .record_pushes_locked(&AuditCtx::DAEMON, id, &super::pushes::Pusher::default())
                .await
            {
                Ok(r) => {
                    if let Some(commit) = r.blocked
                        && self.current_version_of(id)? == Some(expected)
                    {
                        return Err(super::pushes::push_refused(&commit));
                    }
                }
                Err(e) => {
                    tracing::warn!(artifact = id.as_str(), error = %e, "could not record pushed commits")
                }
            }
        }
        self.record_version_locked(ctx, id, expected, p, prev, session_id, step, then)
            .await
    }

    /// Clears version `n` of `id`, which no row records, when a step's
    /// killed write left it. Under the home's lock and `id`'s content lock
    /// no attempt of any step is writing, so a step's mark on unrecorded
    /// content is always a killed process's, and any writer of `n` may take
    /// the version: content whose step may still commit (its own, the step
    /// writing now's, or another's) is removed and that step given a new
    /// nonce (its mark was readable on that content, so a commit copying it
    /// is a push; removed first, then renewed, so a process killed between
    /// the two leaves nothing under the old mark), and its resume then sees
    /// the version moved; a step's that can never commit is removed and its
    /// mark forgotten. A mark the store never gave stays, and refuses the
    /// write as `version_present`. The store, not the content, says whose it
    /// is (the content module's Ordering). Under `id`'s content lock, with
    /// the artifact at `n - 1`.
    pub(super) async fn clear_stray_locked(
        &self,
        id: &ArtifactId,
        n: u32,
        own: Option<&str>,
    ) -> Result<()> {
        let Some(mark) = self.content.unrecorded_step(id, n).await? else {
            return Ok(());
        };
        match self.mark_of(id, n, &mark, own)? {
            super::jobs::MarkOf::Own | super::jobs::MarkOf::Live => {
                self.content.remove_version(id, n).await?;
                self.renew_step_mark(&mark)?;
            }
            super::jobs::MarkOf::Dead => {
                self.content.remove_version(id, n).await?;
                self.forget_step_mark(&mark)?;
            }
            super::jobs::MarkOf::Foreign => {}
        }
        Ok(())
    }

    /// What untitled artifact `id` shows for a title once version `n`
    /// (written from `p`, with `files`, after `prev`) is current: its
    /// page's `<title>` ([`clax_core::html_title`]), read when the
    /// version's `index.html` is not the previous one's. `None` keeps what
    /// it shows: `p` gives the artifact a title of its own, the artifact
    /// has one, its page is unchanged, or its page names no title.
    async fn shown_title_of(
        &self,
        id: &ArtifactId,
        n: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<Option<String>> {
        if own_title(p).is_some() {
            return Ok(None);
        }
        let untitled = self.with_read(|c| {
            Ok(c.query_row(
                "SELECT untitled FROM artifacts WHERE id = ?1",
                params![id.as_str()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?)
        })?;
        if untitled.unwrap_or(0) == 0 {
            return Ok(None);
        }
        let hash = |m: &BTreeMap<String, FileMeta>| m.get(INDEX).and_then(|f| f.sha256.clone());
        if n > 1 && hash(prev).is_some() && hash(prev) == hash(files) {
            return Ok(None);
        }
        let bytes = match p.files.get(INDEX) {
            Some(FileChange::Put(f)) => Some(f.bytes.clone()),
            _ => self.content.read_file(id, n, INDEX).await?,
        };
        Ok(bytes
            .as_deref()
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(clax_core::html_title))
    }

    /// The rest of [`Store::write_version_then_async`], under the content
    /// lock: `step` says how version `expected + 1`'s content comes to be,
    /// written from `p` or a pushed commit adopted as it is. An adopted
    /// commit's `index.html` is carried like any other file.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn record_version_locked<T>(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        session_id: Option<&str>,
        step: VersionStep<'_>,
        then: impl FnOnce(&rusqlite::Transaction<'_>, u32) -> Result<T>,
    ) -> Result<(Artifact, Version, T)> {
        if let Some(caps) = &p.capabilities {
            // The publish check has no artifact ID; a declaration may not
            // read or share with its own artifact.
            clax_core::db::ReadDecl::from_capabilities(caps, id.as_str())?;
        }
        let contracted = self.contract_of_step(id, expected, p, prev, step).await?;
        let p = contracted.publish.as_ref().unwrap_or(p);
        let stored_root = contracted.stored_root;
        let n = expected + 1;
        let adopt = matches!(step, VersionStep::Adopt(_));
        let carried = carried_of(prev, p, adopt);
        let carried_paths: Vec<String> = match step {
            VersionStep::Restore { unchanged, .. } => unchanged.to_vec(),
            _ => carried.iter().map(|p| (*p).clone()).collect(),
        };
        check_collisions(carried.iter().copied().chain(put_paths(p)))?;
        if let Some(current) = self.current_version_of(id)?
            && current != expected
        {
            return Err(CoreError::Conflict { current });
        }
        // The packs it lists, checked before anything of it is written
        // (`crate::packs`).
        self.check_version_packs(id, expected, p, &carried, prev)
            .await?;
        self.clear_stray_locked(id, n, p.step.as_deref()).await?;
        // The step's mark as the store holds it now: a new one once its
        // own stray was removed.
        let step_mark = self.held_step_mark(p.step.as_deref())?;
        let mut files: BTreeMap<String, FileMeta> = BTreeMap::new();
        for path in &carried {
            let mut meta = prev[*path].clone();
            if meta.sha256.is_none() {
                // Written before file hashes: hash the stored bytes.
                let bytes = self
                    .content
                    .read_file(id, expected, path)
                    .await?
                    .ok_or_else(|| clax_core::content::missing(id, expected, path))?;
                meta.sha256 = Some(sha256_hex(&bytes));
            }
            files.insert((*path).clone(), meta);
        }
        let mut put = Vec::new();
        for (path, change) in &p.files {
            if let FileChange::Put(f) = change {
                put.push(NewFile {
                    path,
                    bytes: &f.bytes,
                    content_type: &f.content_type,
                });
                files.insert(
                    path.clone(),
                    FileMeta {
                        content_type: f.content_type.clone(),
                        size: f.bytes.len() as u64,
                        sha256: Some(sha256_hex(&f.bytes)),
                    },
                );
            }
        }
        if expected > 0
            && matches!(
                step,
                VersionStep::Write | VersionStep::Restore { .. } | VersionStep::Candidate { .. }
            )
        {
            // Every agent's repository token blind to the publisher goes
            // before the commit exists (an adopted commit's were revoked
            // before it was recorded; a new artifact has none): refused
            // when one cannot be.
            let person = match &p.person {
                Some(person) => Some(person.clone()),
                None => match session_id {
                    Some(sid) => self.get_session(sid)?.and_then(|s| s.person),
                    None => None,
                },
            };
            self.revoke_blind_tokens(id, &[Author::of_token(person.as_deref())])
                .await
                .map_err(|e| {
                    CoreError::invalid(
                        "repo_unavailable",
                        format!(
                            "a repository token that may not see this version could not be revoked, so it is not published: {e}"
                        ),
                    )
                })?;
        }
        // Whether this call made `n` (an adopted commit may already be it).
        let written = match step {
            VersionStep::Write | VersionStep::Restore { .. } | VersionStep::Candidate { .. } => {
                let write = VersionWrite {
                    carry: carried.iter().map(|p| p.as_str()).collect(),
                    put,
                    meta: VersionMeta {
                        step: step_mark,
                        ..self.version_meta(p, session_id)?
                    },
                };
                self.content
                    .write_version(id, n, &write)
                    .await
                    .map(|()| true)
            }
            VersionStep::Adopt(commit) => self.content.tag_pushed(id, n, commit).await,
        };
        let made = match written {
            Ok(made) => made,
            Err(e) => {
                // Another process may have written `n` and recorded it.
                return Err(match self.current_version_of(id)? {
                    Some(current) if current != expected => CoreError::Conflict { current },
                    _ => version_present(id, n, e),
                });
            }
        };
        let shown = self.shown_title_of(id, n, p, prev, &files).await?;
        let now = self.now();
        let files_json = serde_json::to_string(&files).expect("serialisable map");
        let content_sha256 = content_manifest_sha256(&files);
        let result = self.with_tx(|tx| {
            let current: u32 = tx.query_row(
                "SELECT current_version FROM artifacts WHERE id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )?;
            if current != expected {
                return Err(CoreError::Conflict { current });
            }
            // The publisher's person; a page's own version also keeps the
            // previous version's publisher, fixed now; and each file's
            // authors (spec §5.1, M11).
            let (authors, written) =
                version_authors(tx, id.as_str(), expected, p, session_id, &files)?;
            tx.execute(
                "INSERT INTO versions (artifact_id, n, label, created_at, session_id, files_json, note,
                    content_sha256, person, by_page, file_authors_json, capabilities_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                         COALESCE(?12, (SELECT capabilities_json FROM artifacts WHERE id = ?1)))",
                params![
                    id.as_str(),
                    n,
                    p.label,
                    now,
                    session_id,
                    files_json,
                    p.note,
                    content_sha256,
                    authors.person,
                    p.by_page,
                    authors
                        .files
                        .as_ref()
                        .map(|f| serde_json::to_string(f).expect("serialisable map")),
                    p.capabilities.as_ref().map(|c| c.to_string()),
                ],
            )?;
            link_version(tx, id.as_str(), n, p, &self.now())?;
            // Each text field it sets is its writers' now; the rest keep
            // their authors (spec §8.2).
            let before = tx.query_row(
                &format!("{SELECT} WHERE id = ?1"),
                params![id.as_str()],
                row_to_artifact,
            )??;
            // A title an untitled artifact takes from its page is that
            // page's writers'.
            let mut set = fields_set(p, expected == 0);
            if shown.is_some() && !set.contains(&"title") {
                set.push("title");
            }
            let text = text_authors(
                before.authors.text,
                before.authors.creator.as_deref(),
                &set,
                &written,
            );
            tx.execute(
                "UPDATE artifacts SET current_version = ?2, updated_at = ?3,
                    title = COALESCE(?4, ?10, title), description = COALESCE(?5, description), icon = COALESCE(?6, icon),
                    capabilities_json = COALESCE(?7, capabilities_json), text_authors_json = ?8,
                    contract_version = COALESCE(?9, contract_version),
                    untitled = CASE WHEN ?4 IS NULL THEN untitled ELSE 0 END
                 WHERE id = ?1",
                params![
                    id.as_str(),
                    n,
                    now,
                    own_title(p),
                    p.description,
                    p.icon,
                    p.capabilities.as_ref().map(|c| c.to_string()),
                    text,
                    stored_root,
                    shown,
                ],
            )?;
            if let Some(caps) = &p.capabilities {
                self.drop_undeclared_grants(tx, ctx, id, caps)?;
                super::capability_approvals::narrow_in(self, tx, ctx, id, caps)?;
            }
            super::inbox::note_version(
                tx,
                id.as_str(),
                n,
                session_id,
                p.note.as_deref(),
                &self.now(),
            )?;
            if let VersionStep::Candidate { id: c, .. } = step {
                super::candidates::publish_candidate_in(tx, id, c, n, &self.now())?;
            }
            // Last, so it sees the artifact as the version leaves it (its
            // capabilities among them).
            let extra = then(tx, n)?;
            let a = tx.query_row(
                &format!("{SELECT} WHERE id = ?1"),
                params![id.as_str()],
                row_to_artifact,
            )??;
            let mut v = tx.query_row(
                &format!("{SELECT_VERSION} WHERE artifact_id = ?1 AND n = ?2"),
                params![id.as_str(), n],
                row_to_version,
            )??;
            fill_addresses(tx, id, std::slice::from_mut(&mut v))?;
            let page = if a.kind == KIND_LIVE {
                live_page_of_conn(tx, id.as_str())?
            } else {
                None
            };
            if expected == 0 && a.kind != KIND_LIVE {
                self.record_audit(tx, ctx, create_record(&a, &v.created_at))?;
            }
            let mut rec = version_record(&a, &v, &carried_paths, Some(p.by_page), page.as_ref());
            match step {
                VersionStep::Restore { from, .. } => rec = rec.with("restored_from", from),
                VersionStep::Candidate { id: c, .. } => rec = rec.with("candidate", c),
                VersionStep::Write | VersionStep::Adopt(_) => {}
            }
            self.record_audit(tx, ctx, rec)?;
            Ok((a, v, extra))
        });
        // No other writer can hold `n`: this one made it under the lock.
        // An adopted commit that already was `n` may be another process's
        // recorded version, so it stays.
        if result.is_err()
            && made
            && let Err(e) = match step {
                VersionStep::Write
                | VersionStep::Restore { .. }
                | VersionStep::Candidate { .. } => self.content.remove_version(id, n).await,
                VersionStep::Adopt(commit) => self.content.untag_pushed(id, n, commit).await,
            }
        {
            // Left unrecorded: never served, and listed by `clax doctor`.
            tracing::warn!(
                artifact = id.as_str(),
                n,
                error = %e,
                "could not remove an unrecorded version's files"
            );
        }
        result
    }

    /// The root contract a version made over version `expected` of `id`
    /// from `p` by `step` (`prev`: version `expected`'s files) is served
    /// and stored under, and what the contract asks of it: the root that
    /// applies (a restored version's own, a candidate's own, else the
    /// declared one, else the previous version's; a write with none of
    /// them is given one) satisfies every capability's `version`; a write
    /// is given that root in its `clax.json` ([`Store::with_root`]); and
    /// the artifact stores the version's root, the legacy one for a
    /// version that names none, but an exempt artifact's
    /// ([`Store::contract_exempt`]) written with none, which keeps the
    /// stored one. Called by [`Store::record_version_locked`] and, for a
    /// proposal, before its files are kept as a candidate
    /// (`crate::candidates`), so a candidate keeps, is checked on, and
    /// publishes the `clax.json` the version would have been written with.
    /// Under `id`'s content lock.
    ///
    /// # Errors
    /// [`clax_core::contract::check`]'s; the content store's.
    pub(super) async fn contract_of_step(
        &self,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        prev: &BTreeMap<String, FileMeta>,
        step: VersionStep<'_>,
    ) -> Result<Contracted> {
        // The previous version's `clax.json`, which a version that sends
        // none carries forward with its root.
        let manifest = clax_core::manifest::MANIFEST_PATH;
        let prev_manifest = match prev.get(manifest) {
            Some(_) if expected > 0 => self
                .content
                .read_file(id, expected, manifest)
                .await?
                .and_then(|bytes| clax_core::manifest::parse(&bytes).ok()),
            _ => None,
        };
        // A live page's versions, snapshots of a page elsewhere, are
        // written against no contract.
        let exempt = self.contract_exempt(id)?;
        // The root that applies: a restored version's own, a candidate's
        // own (its files were given their root when it was proposed),
        // else the declared one, else the previous version's. A write
        // with none of them is given one: the legacy root after a version
        // that names none (one from before root contracts), and for an
        // artifact's first version the one its page text calls for
        // ([`clax_core::contract::infer`]). A pushed commit is adopted as
        // it is, so its tree's `clax.json` alone names its root.
        let carried_root = prev_manifest.as_ref().and_then(|m| m.contract);
        let root = match step {
            VersionStep::Restore { root, .. } => root,
            VersionStep::Candidate { restored: true, .. } => match p.files.get(manifest) {
                Some(FileChange::Put(f)) => clax_core::manifest::root_of(&f.bytes),
                _ => None,
            },
            VersionStep::Adopt(_)
            | VersionStep::Candidate {
                restored: false, ..
            } => p.contract.or(carried_root),
            VersionStep::Write => p.contract.or(carried_root).or_else(|| {
                if exempt {
                    None
                } else if expected > 0 {
                    Some(clax_core::contract::Version::LEGACY)
                } else {
                    Some(clax_core::contract::infer(&p.files))
                }
            }),
        };
        if root.is_some() || p.capabilities.is_some() {
            let caps = p.capabilities.clone().unwrap_or(serde_json::Value::Null);
            clax_core::contract::check(root, &caps, clax_core::contract::Served::get())?;
        }
        // A `clax.json` of the page's own, published before the file
        // meant anything and no manifest, is carried as any file is by a
        // write that names nothing: the version then names no root.
        let own_file = expected > 0 && prev.contains_key(manifest) && prev_manifest.is_none();
        let keeps_own = own_file && p.contract.is_none() && !p.files.contains_key(manifest);
        let rooted = match step {
            VersionStep::Write if !keeps_own => {
                self.with_root(id, p, prev_manifest.as_ref(), root)?
            }
            _ => None,
        };
        let p = rooted.as_ref().unwrap_or(p);
        let carried = carried_of(prev, p, matches!(step, VersionStep::Adopt(_)));
        // The root the new version is served under: its `clax.json`'s,
        // written or carried. A written version's names the root that
        // applies ([`Store::with_root`]); a restore re-serves version
        // `from`'s files and declaration as they were, a pushed commit's
        // tree is the version, and a live page declares none: each may
        // name none, and is then served as the legacy root is.
        let version_root = match p.files.get(manifest) {
            Some(FileChange::Put(f)) => clax_core::manifest::root_of(&f.bytes),
            Some(FileChange::Remove) => None,
            None if carried.iter().any(|path| *path == manifest) => carried_root,
            None => None,
        };
        // What the artifact stores as its root after the version, a record
        // of the latest: the version's own, the legacy one for a version
        // that names none. A version an exempt artifact writes with none
        // keeps the stored one.
        let stored_root = match (version_root, step) {
            (
                None,
                VersionStep::Write
                | VersionStep::Adopt(_)
                | VersionStep::Candidate {
                    restored: false, ..
                },
            ) if exempt => None,
            (root, _) => Some(clax_core::contract::stamp(root)),
        };
        Ok(Contracted {
            publish: rooted,
            stored_root,
        })
    }

    /// `p`, the next version of `id` written from a publish, with root
    /// contract `root` (the one in force) written into its `clax.json`, so
    /// the version names the root it is served under: into the one
    /// rendered from the `capabilities` argument
    /// ([`ValidatedPublish::rendered_manifest`]), into one the publisher
    /// sent naming no `contract`, and, when the publish sends none (or
    /// removes it), into the previous version's (`prev_manifest`), or a new
    /// one declaring the artifact's capabilities. `None` when nothing
    /// changes: no root (a live page's version, which declares none), a
    /// `clax.json` the publisher sent naming a `contract`, which is written
    /// as sent, or a file, sent or carried, that already names `root`.
    fn with_root(
        &self,
        id: &ArtifactId,
        p: &ValidatedPublish,
        prev_manifest: Option<&clax_core::manifest::Manifest>,
        root: Option<clax_core::contract::Version>,
    ) -> Result<Option<ValidatedPublish>> {
        use clax_core::manifest::{MANIFEST_PATH, Manifest, parse, render};
        let Some(root) = root else {
            return Ok(None);
        };
        // The packs the file being rewritten names (`packs`) stay named,
        // and a file rendered from the `capabilities` argument alone keeps
        // the packs the previous version's names.
        let (capabilities, packs) = match p.files.get(MANIFEST_PATH) {
            Some(FileChange::Put(f)) => {
                let m = parse(&f.bytes)?;
                let kept = if p.rendered_manifest {
                    prev_manifest.and_then(|m| m.packs.clone())
                } else {
                    None
                };
                // A file the publisher sent naming a root is written as
                // sent; one naming none, and the daemon's own, take the
                // current root.
                if (m.contract == Some(root) && (m.packs.is_some() || kept.is_none()))
                    || (m.contract.is_some() && !p.rendered_manifest)
                {
                    return Ok(None);
                }
                let packs = m.packs.or(kept);
                (m.capabilities, packs)
            }
            Some(FileChange::Remove) => (
                p.capabilities
                    .clone()
                    .unwrap_or_else(|| serde_json::json!({})),
                None,
            ),
            None => match prev_manifest {
                Some(m) if m.contract == Some(root) => return Ok(None),
                Some(m) => (m.capabilities.clone(), m.packs.clone()),
                None => (
                    match &p.capabilities {
                        Some(c) => c.clone(),
                        None => self
                            .get_artifact(id)?
                            .map_or_else(|| serde_json::json!({}), |a| a.capabilities),
                    },
                    None,
                ),
            },
        };
        let mut q = p.clone();
        q.files.insert(
            MANIFEST_PATH.to_string(),
            FileChange::Put(DecodedFile {
                bytes: render(&Manifest {
                    contract: Some(root),
                    capabilities,
                    packs,
                }),
                content_type: clax_core::publish::content_type_for(MANIFEST_PATH),
            }),
        );
        q.rendered_manifest = true;
        Ok(Some(q))
    }

    /// The root contract version `n` of `id` is served under: the one its
    /// `clax.json` names ([`clax_core::manifest::root_of`]); `None`
    /// (legacy) when it has no `clax.json`, or one naming no `contract`.
    ///
    /// # Errors
    /// `Corrupt` when the version's `files_json` is malformed; content
    /// store errors.
    pub async fn version_root(
        &self,
        id: &ArtifactId,
        n: u32,
    ) -> Result<Option<clax_core::contract::Version>> {
        let path = clax_core::manifest::MANIFEST_PATH;
        if self.file_meta(id, n, path)?.is_none() {
            return Ok(None);
        }
        Ok(self
            .content
            .read_file(id, n, path)
            .await?
            .as_deref()
            .and_then(clax_core::manifest::root_of))
    }

    /// Who publishes `p` from `session_id`, for the content store: the
    /// person [`version_authors`] records (`p.person`, else the session's,
    /// else the owner's public ID) with their display name, the session's
    /// agent name (its name, else its harness), the note, and the step mark
    /// `p.step`.
    pub(super) fn version_meta(
        &self,
        p: &ValidatedPublish,
        session_id: Option<&str>,
    ) -> Result<VersionMeta> {
        let meta = self.publisher_meta(p.person.as_deref(), session_id, p.note.as_deref())?;
        Ok(VersionMeta {
            step: p.step.clone(),
            ..meta
        })
    }

    /// [`Store::version_meta`] of a version published as `person` (a
    /// public ID; `None`: the session's person, else the owner) from
    /// `session_id`, with `note`.
    pub(super) fn publisher_meta(
        &self,
        person: Option<&str>,
        session_id: Option<&str>,
        note: Option<&str>,
    ) -> Result<VersionMeta> {
        self.with_read(|c| {
            let session: Option<(Option<String>, Option<String>, String)> = match session_id {
                Some(sid) => c
                    .query_row(
                        "SELECT person, name, harness FROM sessions WHERE id = ?1",
                        params![sid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?,
                None => None,
            };
            let person = person
                .map(str::to_string)
                .or_else(|| session.as_ref().and_then(|s| s.0.clone()))
                .filter(|person| person != OWNER);
            let viewer: Option<(String, Option<String>)> = match &person {
                Some(public_id) => c
                    .query_row(
                        "SELECT public_id, display_name FROM viewers WHERE public_id = ?1",
                        params![public_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .or_else(|| Some((public_id.clone(), None))),
                None => c
                    .query_row(
                        "SELECT public_id, display_name FROM viewers WHERE owner = 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?,
            };
            let (person, person_name) = viewer.map_or((None, None), |(id, name)| (Some(id), name));
            Ok(VersionMeta {
                person,
                person_name: person_name.filter(|n| !n.trim().is_empty()),
                agent: session.map(|(_, name, harness)| name.unwrap_or(harness)),
                note: note.filter(|n| !n.trim().is_empty()).map(str::to_string),
                step: None,
            })
        })
    }

    /// Whether artifact `id`'s new versions are written with no root
    /// contract, where every other artifact's are given one
    /// ([`Store::record_version_locked`]): only a live page, whose versions
    /// are snapshots of a page elsewhere, written against no contract. An
    /// app, its drafts and every other artifact name one.
    pub(super) fn contract_exempt(&self, id: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT kind = ?2 FROM artifacts WHERE id = ?1",
                params![id.as_str(), KIND_LIVE],
                |r| r.get::<_, Option<bool>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or(false))
        })
    }

    /// The artifact's `current_version`, deleted or not; `None` when there
    /// is no such row.
    pub(super) fn current_version_of(&self, id: &ArtifactId) -> Result<Option<u32>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT current_version FROM artifacts WHERE id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Version `n` of artifact `id`, or `None`.
    ///
    /// # Errors
    /// `Corrupt` when its `files_json` is malformed.
    pub fn get_version(&self, id: &ArtifactId, n: u32) -> Result<Option<Version>> {
        self.with_read(|c| {
            let Some(mut v) = c
                .query_row(
                    &format!("{SELECT_VERSION} WHERE artifact_id = ?1 AND n = ?2"),
                    params![id.as_str(), n],
                    row_to_version,
                )
                .optional()?
                .transpose()?
            else {
                return Ok(None);
            };
            fill_addresses(c, id, std::slice::from_mut(&mut v))?;
            Ok(Some(v))
        })
    }

    /// The versions `ns` of `id` that exist, in one query, by number.
    ///
    /// # Errors
    /// The store's; `Corrupt` for a malformed row.
    pub fn versions_at(&self, id: &ArtifactId, ns: &[u32]) -> Result<BTreeMap<u32, Version>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(&format!(
                "{SELECT_VERSION} WHERE artifact_id = ?1 AND n IN (SELECT value FROM json_each(?2))"
            ))?;
            let mut versions = stmt
                .query_map(
                    params![id.as_str(), serde_json::to_string(ns).expect("numbers")],
                    row_to_version,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            fill_addresses(c, id, &mut versions)?;
            Ok(versions.into_iter().map(|v| (v.n, v)).collect())
        })
    }

    /// Every version of the artifact, oldest first (ascending `n`). Versions with
    /// a malformed `files_json` are logged and left out.
    pub fn list_versions(&self, id: &ArtifactId) -> Result<Vec<Version>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(&format!(
                "{SELECT_VERSION} WHERE artifact_id = ?1 ORDER BY n"
            ))?;
            let mut versions = skip_corrupt(
                stmt.query_map(params![id.as_str()], row_to_version)?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            )?;
            fill_addresses(c, id, &mut versions)?;
            Ok(versions)
        })
    }

    /// The metadata of `path` in version `n`, only for files recorded in that
    /// version. `Corrupt` when that version's `files_json` is malformed.
    pub fn file_meta(&self, id: &ArtifactId, n: u32, path: &str) -> Result<Option<FileMeta>> {
        let Some(mut v) = self.get_version(id, n)? else {
            return Ok(None);
        };
        Ok(v.files.remove(path))
    }

    /// The bytes and metadata of `path` in version `n`, read from the
    /// content store, only for files recorded in that version; `None` also
    /// when the recorded file's bytes are missing. `Corrupt` when that
    /// version's `files_json` is malformed.
    pub fn read_file(
        &self,
        id: &ArtifactId,
        n: u32,
        path: &str,
    ) -> Result<Option<(Vec<u8>, FileMeta)>> {
        self.block_on(self.read_file_async(id, n, path))
    }

    /// What artifact `id` would show for a title without one of its own:
    /// its current version's page's `<title>`, else `Untitled`
    /// ([`clax_core::publish::shown_title`]). `NotFound` for an unknown
    /// artifact.
    pub async fn page_title_async(&self, id: &ArtifactId) -> Result<String> {
        let n = self.current_version_of(id)?.ok_or(CoreError::NotFound)?;
        let page = self.read_file_async(id, n, INDEX).await?;
        Ok(clax_core::publish::shown_title(
            page.as_ref().map(|(b, _)| b.as_slice()),
        ))
    }

    /// [`Store::read_file`], awaiting its content store.
    pub async fn read_file_async(
        &self,
        id: &ArtifactId,
        n: u32,
        path: &str,
    ) -> Result<Option<(Vec<u8>, FileMeta)>> {
        let Some(meta) = self.file_meta(id, n, path)? else {
            return Ok(None);
        };
        Ok(self
            .content
            .read_file(id, n, path)
            .await?
            .map(|bytes| (bytes, meta)))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use crate::Store;
    use crate::artifacts::MetaPatch;
    use crate::test_util::DAEMON;
    use clax_core::Home;

    use crate::test_util::store;

    #[test]
    fn open_twice_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        Store::open(&home).unwrap();
        Store::open(&home).unwrap();
        assert!(home.db_path().exists());
    }

    #[test]
    fn an_artifact_is_created_with_the_comments_it_is_given() {
        let (_d, store) = store();
        let page = || {
            let req: clax_core::publish::PublishRequest =
                serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                    "title": "Tide Clock",
                    "files": {"index.html": {"content": "<p>tide</p>", "encoding": "utf8"}}
                }))
                .unwrap();
            clax_core::publish::validate(req).unwrap()
        };
        for on in [false, true] {
            let (a, v) = store
                .create_artifact_with_comments(DAEMON, page(), None, on)
                .unwrap();
            assert_eq!(v.n, 1);
            let id = clax_core::ArtifactId::parse(&a.id).unwrap();
            assert_eq!(store.comments_on(&id).unwrap(), on, "{on}");
        }
    }

    #[test]
    fn comments_default_on_and_toggle() {
        let (_d, store) = store();
        let a = crate::test_util::artifact(&store, None);
        assert!(store.comments_on(&a).unwrap());
        store.set_comments(DAEMON, &a, false).unwrap();
        assert!(!store.comments_on(&a).unwrap());
        // Setting it to what it is changes nothing.
        store.set_comments(DAEMON, &a, false).unwrap();
        assert!(!store.comments_on(&a).unwrap());
        store.set_comments(DAEMON, &a, true).unwrap();
        assert!(store.comments_on(&a).unwrap());
        // Each other artifact keeps its own.
        let b = crate::test_util::artifact(&store, None);
        store.set_comments(DAEMON, &b, false).unwrap();
        assert!(store.comments_on(&a).unwrap());
        let changes: i64 = store
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM audit_events WHERE kind = 'artifact.update'
                     AND json_extract(body, '$.fields.comments') IS NOT NULL",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(changes, 4);
        store.delete_artifact(DAEMON, &a).unwrap();
        assert!(matches!(
            store.comments_on(&a),
            Err(clax_core::CoreError::NotFound)
        ));
        assert!(matches!(
            store.set_comments(DAEMON, &a, true),
            Err(clax_core::CoreError::NotFound)
        ));
    }

    #[test]
    fn list_orders_pinned_first_then_recent() {
        let (_d, store) = store();
        let a = store.insert_artifact_for_test("A", "2026-01-01T00:00:00.000Z");
        let b = store.insert_artifact_for_test("B", "2026-01-02T00:00:00.000Z");
        let c = store.insert_artifact_for_test("C", "2026-01-03T00:00:00.000Z");
        store.set_pinned(DAEMON, &a, true).unwrap();
        let titles: Vec<String> = store
            .list_artifacts()
            .unwrap()
            .into_iter()
            .map(|x| x.title)
            .collect();
        assert_eq!(titles, vec!["A", "C", "B"]);
        let _ = (b, c);
    }

    #[test]
    fn list_breaks_updated_at_ties_by_id() {
        let (_d, store) = store();
        let mut ids: Vec<String> = (0..6)
            .map(|i| {
                store
                    .insert_artifact_for_test(&format!("T{i}"), "2026-01-01T00:00:00.000Z")
                    .as_str()
                    .to_string()
            })
            .collect();
        ids.sort();
        let listed: Vec<String> = store
            .list_artifacts()
            .unwrap()
            .into_iter()
            .map(|x| x.id)
            .collect();
        assert_eq!(listed, ids);
    }

    #[test]
    fn corrupt_rows_are_skipped_in_lists_and_named_on_lookup() {
        let (_d, store) = store();
        let mk = || {
            let (a, _) = store
                .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
                .unwrap();
            clax_core::ArtifactId::parse(&a.id).unwrap()
        };
        let good = mk();
        let bad = mk();
        let old_bad = mk();
        store
            .publish_version(
                DAEMON,
                &old_bad,
                publish(&[("index.html", Some("v2"))], Some(1)),
                None,
            )
            .unwrap();
        store
            .with_write(|c| {
                c.execute(
                    "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
                    rusqlite::params![bad.as_str()],
                )?;
                c.execute(
                    "UPDATE versions SET files_json = '{' WHERE artifact_id = ?1 AND n = 1",
                    rusqlite::params![old_bad.as_str()],
                )?;
                Ok(())
            })
            .unwrap();

        let mut listed: Vec<String> = store
            .list_artifacts()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        listed.sort();
        let mut expected = vec![good.as_str().to_string(), old_bad.as_str().to_string()];
        expected.sort();
        assert_eq!(listed, expected);
        match store.get_artifact(&bad).unwrap_err() {
            clax_core::CoreError::Corrupt {
                artifact_id,
                column,
                version,
            } => {
                assert_eq!(artifact_id, bad.as_str());
                assert_eq!(column, "capabilities_json");
                assert_eq!(version, None);
            }
            e => panic!("{e:?}"),
        }

        let versions: Vec<u32> = store
            .list_versions(&old_bad)
            .unwrap()
            .iter()
            .map(|v| v.n)
            .collect();
        assert_eq!(versions, [2]);
        assert!(matches!(
            store.get_version(&old_bad, 1).unwrap_err(),
            clax_core::CoreError::Corrupt {
                version: Some(1),
                column: "files_json",
                ..
            }
        ));
        assert!(matches!(
            store.file_meta(&old_bad, 1, "index.html").unwrap_err(),
            clax_core::CoreError::Corrupt { .. }
        ));
        assert!(matches!(
            store
                .publish_version(
                    DAEMON,
                    &bad,
                    publish(&[("index.html", Some("v2"))], Some(1)),
                    None
                )
                .unwrap_err(),
            clax_core::CoreError::Corrupt { .. }
        ));

        let rows = store.corrupt_rows().unwrap();
        let mut want = vec![
            super::CorruptRow {
                artifact_id: bad.as_str().to_string(),
                version: None,
                column: "capabilities_json",
            },
            super::CorruptRow {
                artifact_id: old_bad.as_str().to_string(),
                version: Some(1),
                column: "files_json",
            },
        ];
        want.sort_by(|a, b| a.artifact_id.cmp(&b.artifact_id));
        assert_eq!(rows, want);
    }

    #[test]
    fn delete_succeeds_when_the_directory_is_missing_or_cannot_be_removed() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, store) = store();
        let gone = store.insert_artifact_for_test("A", "2026-01-01T00:00:00.000Z");
        store.delete_artifact(DAEMON, &gone).unwrap();
        assert!(store.get_artifact(&gone).unwrap().is_none());

        if nix::unistd::geteuid().is_root() {
            eprintln!("skipping unremovable-directory case: root ignores directory modes");
            return;
        }

        let stuck = store.insert_artifact_for_test("B", "2026-01-01T00:00:00.000Z");
        let locked = store.home().artifact_dir(&stuck).join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("f"), "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = store.delete_artifact(DAEMON, &stuck);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        result.unwrap();
        assert!(store.get_artifact(&stuck).unwrap().is_none());
        assert!(locked.join("f").exists(), "removal really failed");
    }

    #[test]
    fn update_meta_patches_only_given_fields() {
        let (_d, store) = store();
        let id = store.insert_artifact_for_test("A", "2026-01-01T00:00:00.000Z");
        let a = store
            .update_meta(
                DAEMON,
                &id,
                MetaPatch {
                    description: Some("d".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(a.title, "A");
        assert_eq!(a.description.as_deref(), Some("d"));
        assert!(!a.pinned);
    }

    #[test]
    fn delete_hides_from_get_and_list_and_removes_dir() {
        let (_d, store) = store();
        let id = store.insert_artifact_for_test("A", "2026-01-01T00:00:00.000Z");
        clax_core::content::wait(store.content().put_clip(&id, "t1", b"png")).unwrap();
        store.delete_artifact(DAEMON, &id).unwrap();
        assert!(store.get_artifact(&id).unwrap().is_none());
        assert!(store.list_artifacts().unwrap().is_empty());
        assert_eq!(crate::test_util::content_clip(&store, &id, "t1"), None);
        assert!(matches!(
            store.delete_artifact(DAEMON, &id),
            Err(clax_core::CoreError::NotFound)
        ));
    }

    #[test]
    fn migrations_run_in_transaction_and_version_bumps() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        let store = Store::open(&home).unwrap();

        // After first open, user_version is the number of migrations
        let version: u32 = store
            .with_read(|c| Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?))
            .unwrap();
        let expected = crate::migrations::MIGRATIONS.len() as u32;
        assert_eq!(version, expected);

        // Opening a second time should not re-run migrations or error
        let store2 = Store::open(&home).unwrap();
        let version2: u32 = store2
            .with_read(|c| Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(version2, expected);
    }

    use clax_core::publish::{Encoding, FileInput, PublishRequest, validate};
    use rusqlite::params;
    use std::collections::BTreeMap;

    fn publish(
        files: &[(&str, Option<&str>)],
        if_version: Option<u32>,
    ) -> clax_core::publish::ValidatedPublish {
        let files = files
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    v.map(|s| FileInput {
                        content: s.to_string(),
                        encoding: Encoding::Utf8,
                        content_type: None,
                    }),
                )
            })
            .collect::<BTreeMap<_, _>>();
        // Declared as every new version is, unless a clax.json sent declares.
        let contract = (!files.contains_key("clax.json")).then(|| "clax@1.0".to_string());
        validate(PublishRequest {
            title: Some("T".into()),
            description: None,
            icon: None,
            label: None,
            if_version,
            capabilities: None,
            contract,
            files,
            ..Default::default()
        })
        .unwrap()
    }

    fn declaring(
        files: &[(&str, Option<&str>)],
        if_version: Option<u32>,
        caps: serde_json::Value,
    ) -> clax_core::publish::ValidatedPublish {
        let mut p = publish(files, if_version);
        p.capabilities = Some(caps);
        p
    }

    /// A publish of `files` declaring nothing: no `contract` argument.
    fn undeclared(
        files: &[(&str, Option<&str>)],
        if_version: Option<u32>,
    ) -> clax_core::publish::ValidatedPublish {
        let mut p = publish(files, if_version);
        p.contract = None;
        p
    }

    fn root_of(store: &Store, id: &clax_core::ArtifactId, n: u32) -> Option<String> {
        store
            .block_on(store.version_root(id, n))
            .unwrap()
            .map(clax_core::contract::root_wire)
    }

    #[test]
    fn a_new_artifact_that_declares_no_root_is_given_one() {
        let (_d, store) = store();
        let made = |files: &[(&str, Option<&str>)]| {
            let (a, v) = store
                .create_artifact(DAEMON, undeclared(files, None), None)
                .unwrap();
            assert!(v.files.contains_key("clax.json"), "{:?}", v.files.keys());
            let id = clax_core::ArtifactId::parse(&a.id).unwrap();
            (root_of(&store, &id, 1), a.contract_version)
        };
        // A page that calls nothing of the legacy runtime is clax@1.0.
        assert_eq!(
            made(&[("index.html", Some("<p>1"))]),
            (Some("clax@1.0".into()), "clax@1.0".into())
        );
        // One that calls window.claude names the legacy root, and is
        // served as a version from before root contracts is.
        assert_eq!(
            made(&[(
                "index.html",
                Some("<script>await window.claude.use('db')</script>")
            )]),
            (
                Some("claude@0.3".into()),
                clax_core::model::LEGACY_CONTRACT.into()
            )
        );
        // A clax.json sent naming no contract has it written in.
        let sent = r#"{"capabilities": {}}"#;
        assert_eq!(
            made(&[("index.html", Some("<p>1")), ("clax.json", Some(sent))]),
            (Some("clax@1.0".into()), "clax@1.0".into())
        );
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("<p>1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        assert_eq!(root_of(&store, &id, 1).as_deref(), Some("clax@1.0"));
        assert_eq!(a.contract_version, "clax@1.0");
        let sent = r#"{"contract": "clax@1.0", "capabilities": {}}"#;
        let (b, _) = store
            .create_artifact(
                DAEMON,
                undeclared(
                    &[("index.html", Some("<p>1")), ("clax.json", Some(sent))],
                    None,
                ),
                None,
            )
            .unwrap();
        let b = clax_core::ArtifactId::parse(&b.id).unwrap();
        assert_eq!(root_of(&store, &b, 1).as_deref(), Some("clax@1.0"));
    }

    #[test]
    fn a_publish_carries_the_previous_versions_root() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("<p>1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        // No clax.json, no contract: the previous version's file carries.
        let (_, v2) = store
            .publish_version(
                DAEMON,
                &id,
                undeclared(&[("index.html", Some("<p>2"))], Some(1)),
                None,
            )
            .unwrap();
        assert!(v2.files.contains_key("clax.json"));
        assert_eq!(root_of(&store, &id, 2).as_deref(), Some("clax@1.0"));
        // A capabilities argument is written with the carried root.
        let caps = validate(PublishRequest {
            if_version: Some(2),
            capabilities: Some(serde_json::json!({"db": {}})),
            files: BTreeMap::from([(
                "index.html".to_string(),
                Some(FileInput {
                    content: "<p>3".into(),
                    encoding: Encoding::Utf8,
                    content_type: None,
                }),
            )]),
            ..Default::default()
        })
        .unwrap();
        store.publish_version(DAEMON, &id, caps, None).unwrap();
        assert_eq!(root_of(&store, &id, 3).as_deref(), Some("clax@1.0"));
        let written =
            String::from_utf8(crate::test_util::content_file(&store, &id, 3, "clax.json").unwrap())
                .unwrap();
        assert!(written.contains("\"contract\": \"clax@1.0\""), "{written}");
        // A clax.json sent without contract, and a removal of it, carry
        // the root too: it is written into the version's clax.json.
        let sent = r#"{"capabilities": {"db": {}}}"#;
        for (n, files) in [
            &[("index.html", Some("<p>4")), ("clax.json", Some(sent))][..],
            &[("index.html", Some("<p>5")), ("clax.json", None)][..],
        ]
        .into_iter()
        .enumerate()
        {
            let n = 3 + n as u32;
            store
                .publish_version(DAEMON, &id, undeclared(files, Some(n)), None)
                .unwrap();
            assert_eq!(root_of(&store, &id, n + 1).as_deref(), Some("clax@1.0"));
        }
    }

    #[test]
    fn a_legacy_version_is_restored_as_legacy_and_built_on_under_the_legacy_root() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("<p>1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        store.make_legacy_for_test(&id, 1);
        assert_eq!(root_of(&store, &id, 1), None);
        // Built on with nothing declared, the page stays on the legacy
        // root, which the new version names.
        let (a, _) = store
            .publish_version(
                DAEMON,
                &id,
                undeclared(&[("index.html", Some("<p>2"))], Some(1)),
                None,
            )
            .unwrap();
        assert_eq!(root_of(&store, &id, 2).as_deref(), Some("claude@0.3"));
        assert_eq!(a.contract_version, clax_core::model::LEGACY_CONTRACT);
        // Declared, it is clax@1.0 from then on.
        store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("<p>3"))], Some(2)),
                None,
            )
            .unwrap();
        assert_eq!(root_of(&store, &id, 3).as_deref(), Some("clax@1.0"));
        // A restore re-serves version 1 as it was: legacy, and the stored
        // root reads legacy after it.
        let (a, v) = store.restore_version(DAEMON, &id, 1, 3, None).unwrap();
        assert_eq!(v.n, 4);
        assert_eq!(a.contract_version, clax_core::model::LEGACY_CONTRACT);
        assert_eq!(root_of(&store, &id, 4), None);
        // The next publish declaring nothing carries that.
        store
            .publish_version(
                DAEMON,
                &id,
                undeclared(&[("index.html", Some("<p>5"))], Some(4)),
                None,
            )
            .unwrap();
        assert_eq!(root_of(&store, &id, 5).as_deref(), Some("claude@0.3"));
        // A rooted version restores under its root.
        let (a, v) = store.restore_version(DAEMON, &id, 3, 5, None).unwrap();
        assert_eq!(v.n, 6);
        assert_eq!(a.contract_version, "clax@1.0");
        assert_eq!(root_of(&store, &id, 6).as_deref(), Some("clax@1.0"));
    }

    #[test]
    fn an_app_and_its_drafts_name_a_root_contract_as_any_artifact_does() {
        let (_d, store) = store();
        // An app: made by a session of the Clax app's harness, which any
        // token holder can claim.
        let app = crate::test_util::session(&store, "app", "install-1");
        let (a, _) = store
            .create_artifact(
                DAEMON,
                undeclared(&[("index.html", Some("<p>1"))], None),
                Some(&app),
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        assert_eq!(a.contract_version, "clax@1.0");
        // A later version carries the root, one that removes clax.json too.
        store
            .publish_version(
                DAEMON,
                &id,
                undeclared(&[("index.html", Some("<p>2"))], Some(1)),
                Some(&app),
            )
            .unwrap();
        assert_eq!(root_of(&store, &id, 2).as_deref(), Some("clax@1.0"));
        store
            .publish_version(
                DAEMON,
                &id,
                undeclared(
                    &[("index.html", Some("<p>3")), ("clax.json", None)],
                    Some(2),
                ),
                Some(&app),
            )
            .unwrap();
        assert_eq!(root_of(&store, &id, 3).as_deref(), Some("clax@1.0"));
        // A legacy version of an app is restored as it was, legacy (the
        // Clax app's undo and roll-back), with the declaration it had.
        store.make_legacy_for_test(&id, 1);
        let declared = clax_core::publish::RestoreDeclaration {
            capabilities: Some(serde_json::json!({"db": {}})),
            ..Default::default()
        };
        let (a, v) = store
            .block_on(store.restore_version_declaring_async(
                DAEMON,
                &id,
                1,
                3,
                Some(app.as_str()),
                declared,
            ))
            .unwrap();
        assert_eq!(v.n, 4);
        assert_eq!(a.contract_version, clax_core::model::LEGACY_CONTRACT);
        assert_eq!(root_of(&store, &id, 4), None);
        // A draft, of the app or of a new one, declares its own.
        let d = store
            .create_draft(
                DAEMON,
                Some(&id),
                publish(&[("index.html", Some("<p>d"))], None),
            )
            .unwrap();
        assert_eq!(d.artifact.contract_version, "clax@1.0");
        let rows: i64 = store
            .with_read(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM artifacts WHERE hidden = 1", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(rows, 1, "the draft alone is hidden");
    }

    #[test]
    fn each_version_keeps_its_declaration() {
        let (_d, store) = store();
        let v1 = serde_json::json!({"db": {}});
        let v2 = serde_json::json!({"db": {}, "net": {"hosts": ["a.example"]}});
        let (a, _) = store
            .create_artifact(
                DAEMON,
                declaring(&[("index.html", Some("<p>1"))], None, v1.clone()),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        store
            .publish_version(
                DAEMON,
                &id,
                declaring(&[("index.html", Some("<p>2"))], Some(1), v2.clone()),
                None,
            )
            .unwrap();
        // A version that declares nothing keeps the declaration in force.
        store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("<p>3"))], Some(2)),
                None,
            )
            .unwrap();
        assert_eq!(store.version_capabilities(&a.id, 1).unwrap(), v1);
        assert_eq!(store.version_capabilities(&a.id, 2).unwrap(), v2);
        assert_eq!(store.version_capabilities(&a.id, 3).unwrap(), v2);
        assert!(matches!(
            store.version_capabilities(&a.id, 9),
            Err(clax_core::CoreError::NotFound)
        ));
        // A version whose declaration is not known reads as the current one.
        store
            .with_tx(|tx| {
                tx.execute(
                    "UPDATE versions SET capabilities_json = NULL WHERE artifact_id = ?1 AND n = 1",
                    params![a.id],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.version_capabilities(&a.id, 1).unwrap(), v2);
        // A patch of the declaration changes the current version's too.
        let patch = serde_json::json!({"db": {}, "net": {"hosts": ["b.example"]}});
        store
            .update_meta(
                DAEMON,
                &id,
                MetaPatch {
                    capabilities: Some(patch.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(store.version_capabilities(&a.id, 3).unwrap(), patch);
        assert_eq!(store.version_capabilities(&a.id, 2).unwrap(), v2);
    }

    #[test]
    fn restore_takes_the_restored_versions_declaration() {
        let (_d, store) = store();
        let v1 = serde_json::json!({"db": {}});
        let v2 = serde_json::json!({"db": {}, "net": {"hosts": ["a.example"]}});
        let (a, _) = store
            .create_artifact(
                DAEMON,
                declaring(&[("index.html", Some("<p>1"))], None, v1.clone()),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        store
            .publish_version(
                DAEMON,
                &id,
                declaring(&[("index.html", Some("<p>2"))], Some(1), v2.clone()),
                None,
            )
            .unwrap();
        let (now, v) = store.restore_version(DAEMON, &id, 1, 2, None).unwrap();
        assert_eq!(v.n, 3);
        assert_eq!(now.capabilities, v1);
        assert_eq!(store.version_capabilities(&a.id, 3).unwrap(), v1);
        // An unknown declaration leaves the current one in force.
        store
            .with_tx(|tx| {
                tx.execute(
                    "UPDATE versions SET capabilities_json = NULL WHERE artifact_id = ?1 AND n = 2",
                    params![a.id],
                )?;
                Ok(())
            })
            .unwrap();
        let (now, _) = store.restore_version(DAEMON, &id, 2, 3, None).unwrap();
        assert_eq!(now.capabilities, v1);
        // A fork's version 1 takes the forked version's declaration.
        let (fork, _) = store
            .fork_artifact(DAEMON, &id, Some(1), None, None)
            .unwrap();
        assert_eq!(fork.capabilities, v1);
        assert_eq!(store.version_capabilities(&fork.id, 1).unwrap(), v1);
    }

    #[test]
    fn create_writes_version_1_and_files() {
        let (_d, store) = store();
        let (a, v) = store
            .create_artifact(
                DAEMON,
                publish(
                    &[("index.html", Some("<p>hi")), ("app.js", Some("1"))],
                    None,
                ),
                None,
            )
            .unwrap();
        assert_eq!(a.current_version, 1);
        assert_eq!(v.n, 1);
        assert_eq!(v.files["index.html"].size, 5);
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let file = |p| crate::test_util::content_file(&store, &id, 1, p);
        assert_eq!(file("index.html").unwrap(), b"<p>hi");
        assert_eq!(file("app.js").unwrap(), b"1");
        let (bytes, meta) = store.read_file(&id, 1, "app.js").unwrap().unwrap();
        assert_eq!(bytes, b"1");
        assert_eq!(meta.content_type, "text/javascript");
        assert_eq!(store.file_meta(&id, 1, "app.js").unwrap(), Some(meta));
        assert!(store.read_file(&id, 1, "nope.js").unwrap().is_none());
        assert!(store.file_meta(&id, 1, "nope.js").unwrap().is_none());
    }

    #[test]
    fn an_untitled_artifact_shows_its_pages_title_until_it_has_its_own() {
        let (_d, store) = store();
        let untitled = |files: &[(&str, Option<&str>)], v: Option<u32>| {
            let mut p = publish(files, v);
            p.title = None;
            p
        };
        let (a, _) = store
            .create_artifact(
                DAEMON,
                untitled(&[("index.html", Some("<p>none"))], None),
                None,
            )
            .unwrap();
        assert_eq!((a.title.as_str(), a.untitled), ("Untitled", true));
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let step = |n: u32, files: &[(&str, Option<&str>)]| {
            store
                .publish_version(DAEMON, &id, untitled(files, Some(n)), None)
                .unwrap()
                .0
        };
        // A page that names a title names it; the same page again, or one
        // that names none, keeps it.
        assert_eq!(
            step(1, &[("index.html", Some("<title>Named</title>"))]).title,
            "Named"
        );
        assert_eq!(
            step(
                2,
                &[
                    ("index.html", Some("<title>Named</title>")),
                    ("app.js", Some("1"))
                ]
            )
            .title,
            "Named"
        );
        assert_eq!(step(3, &[("index.html", Some("<p>bare"))]).title, "Named");
        let a = step(4, &[("index.html", Some("<title>Again</title>"))]);
        assert_eq!((a.title.as_str(), a.untitled), ("Again", true));
        // Cleared and set by a metadata edit.
        let a = store
            .update_meta(
                DAEMON,
                &id,
                MetaPatch {
                    title: Some("Own".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!((a.title.as_str(), a.untitled), ("Own", false));
        assert_eq!(
            step(5, &[("index.html", Some("<title>Ignored</title>"))]).title,
            "Own"
        );
        assert_eq!(
            clax_core::content::wait(store.page_title_async(&id)).unwrap(),
            "Ignored"
        );
        let a = store
            .update_meta(
                DAEMON,
                &id,
                MetaPatch {
                    title: Some("Ignored".into()),
                    untitled: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!((a.title.as_str(), a.untitled), ("Ignored", true));
        assert_eq!(
            step(6, &[("index.html", Some("<title>Followed</title>"))]).title,
            "Followed"
        );
        // The edit is recorded with its title as null: it has none.
        let fields: Vec<serde_json::Value> = store
            .with_read(|c| {
                let mut q = c.prepare(
                    "SELECT json_extract(body, '$.fields') FROM audit_events
                     WHERE kind = 'artifact.update' ORDER BY seq",
                )?;
                let rows = q
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .unwrap()
            .iter()
            .map(|t| serde_json::from_str(t).unwrap())
            .collect();
        assert_eq!(
            fields,
            [
                serde_json::json!({"title": "Own"}),
                serde_json::json!({"title": null})
            ]
        );
    }

    #[test]
    fn publish_version_carries_files_forward_and_honours_removals() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(
                    &[
                        ("index.html", Some("v1")),
                        ("a.js", Some("a")),
                        ("b.css", Some("b")),
                    ],
                    None,
                ),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let (a2, v2) = store
            .publish_version(
                DAEMON,
                &id,
                publish(
                    &[
                        ("index.html", Some("v2")),
                        ("b.css", None),
                        ("c.txt", Some("c")),
                    ],
                    Some(1),
                ),
                None,
            )
            .unwrap();
        assert_eq!(a2.current_version, 2);
        assert_eq!(
            v2.files.keys().cloned().collect::<Vec<_>>(),
            vec!["a.js", "c.txt", "clax.json", "index.html"]
        );
        let file = |p| crate::test_util::content_file(&store, &id, 2, p);
        assert_eq!(file("a.js").unwrap(), b"a");
        assert_eq!(file("b.css"), None);
        assert_eq!(
            store
                .list_versions(&id)
                .unwrap()
                .iter()
                .map(|v| v.n)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(store.get_version(&id, 1).unwrap().unwrap().files.len(), 4);
    }

    const X_SHA256: &str = "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881";

    #[test]
    fn content_sha256_matches_manifest_rule() {
        let (_d, store) = store();
        let (a, v) = store
            .create_artifact(
                DAEMON,
                publish(
                    &[("index.html", Some("<p>hi</p>")), ("app.js", Some("x"))],
                    None,
                ),
                None,
            )
            .unwrap();
        // "app.js\0<sha256(x)>\01\nindex.html\0<sha256(<p>hi</p>)>\09\n"
        let expected = "sha256:33754657b6a0ce355999e0dc8adbb0d2c6c2780035a2c1d9e43d707782c3ad9a";
        assert_eq!(v.content_sha256.as_deref(), Some(expected));
        assert_eq!(v.files["app.js"].sha256.as_deref(), Some(X_SHA256));
        assert_eq!(
            v.files["index.html"].sha256.as_deref(),
            Some("0a4735281db700223af63abc387c351f64ea6961a1ef955631df08d96169e772")
        );
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let stored = store.get_version(&id, 1).unwrap().unwrap();
        assert_eq!(stored.content_sha256.as_deref(), Some(expected));
        assert_eq!(stored.files, v.files);
    }

    #[test]
    fn carried_files_keep_their_hash() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(&[("index.html", Some("v1")), ("app.js", Some("x"))], None),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        // The carried file's hash comes from version 1's record, not from
        // re-reading its bytes.
        let c = store.content();
        clax_core::content::wait(c.remove_version(&id, 1)).unwrap();
        let changed = clax_core::content::VersionWrite {
            carry: Vec::new(),
            put: vec![
                clax_core::content::NewFile {
                    path: "index.html",
                    bytes: b"v1",
                    content_type: "text/html",
                },
                clax_core::content::NewFile {
                    path: "app.js",
                    bytes: b"changed in the content store",
                    content_type: "text/javascript",
                },
            ],
            meta: clax_core::content::VersionMeta::default(),
        };
        clax_core::content::wait(c.write_version(&id, 1, &changed)).unwrap();
        let (_, v2) = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v2"))], Some(1)),
                None,
            )
            .unwrap();
        assert_eq!(v2.files["app.js"].sha256.as_deref(), Some(X_SHA256));
        assert_eq!(
            v2.content_sha256,
            clax_core::audit::content_manifest_sha256(&v2.files)
        );
        assert!(v2.content_sha256.is_some());

        // A carried file whose version predates file hashes is hashed from
        // its stored bytes.
        store
            .with_write(|c| {
                c.execute(
                    "UPDATE versions SET files_json = ?2, content_sha256 = NULL
                     WHERE artifact_id = ?1 AND n = 2",
                    params![
                        id.as_str(),
                        r#"{"app.js":{"content_type":"text/javascript","size":28},"index.html":{"content_type":"text/html","size":2}}"#
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        let (_, v3) = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v3"))], Some(2)),
                None,
            )
            .unwrap();
        assert_eq!(
            v3.files["app.js"].sha256.as_deref(),
            Some(clax_core::audit::sha256_hex(b"changed in the content store").as_str())
        );
        assert_eq!(
            v3.content_sha256,
            clax_core::audit::content_manifest_sha256(&v3.files)
        );
    }

    #[test]
    fn stale_if_version_conflicts_and_writes_nothing() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let e = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v2"))], Some(7)),
                None,
            )
            .unwrap_err();
        assert!(matches!(e, clax_core::CoreError::Conflict { current: 1 }));
        let e = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v2"))], None),
                None,
            )
            .unwrap_err();
        assert!(matches!(
            e,
            clax_core::CoreError::Invalid {
                code: "if_version_required",
                ..
            }
        ));
        assert!(!store.home().version_dir(&id, 2).exists());
        assert_eq!(store.get_artifact(&id).unwrap().unwrap().current_version, 1);
    }

    /// Versions 1 (`index.html` "v1", `a.css` "a", `b.css` "b") and 2
    /// (`index.html` "v2", `b.css` "b2", `a.css` carried).
    fn two_versions(store: &Store) -> clax_core::ArtifactId {
        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(
                    &[
                        ("index.html", Some("v1")),
                        ("a.css", Some("a")),
                        ("b.css", Some("b")),
                    ],
                    None,
                ),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        store
            .publish_version(
                DAEMON,
                &id,
                publish(
                    &[("index.html", Some("v2")), ("b.css", Some("b2"))],
                    Some(1),
                ),
                None,
            )
            .unwrap();
        id
    }

    #[test]
    fn a_version_landing_before_the_restore_transaction_is_a_conflict() {
        let (_d, store) = store();
        let id = two_versions(&store);
        let v1 = store.get_version(&id, 1).unwrap().unwrap();
        // The state restore_version sees when version 2 lands after its own
        // check against version 1: the transaction's re-check refuses it.
        let p = super::ValidatedPublish {
            title: None,
            description: None,
            icon: None,
            label: Some("Restored v1".into()),
            if_version: Some(1),
            capabilities: None,
            contract: None,
            files: BTreeMap::new(),
            rendered_manifest: false,
            warnings: Vec::new(),
            note: None,
            note_truncated: false,
            addresses: Vec::new(),
            working_threads: Vec::new(),
            person: None,
            by_page: false,
            hidden: Vec::new(),
            step: None,
            publish_key: None,
        };
        let seq = store.events_after(0, 100).unwrap().last().unwrap().seq;
        let e = store
            .block_on(store.record_version_locked(
                DAEMON,
                &id,
                1,
                &p,
                &v1.files,
                None,
                super::VersionStep::Restore {
                    from: 1,
                    unchanged: &[],
                    root: None,
                },
                |_, _| Ok(()),
            ))
            .unwrap_err();
        assert!(
            matches!(e, clax_core::CoreError::Conflict { current: 2 }),
            "{e:?}"
        );
        assert_eq!(store.get_artifact(&id).unwrap().unwrap().current_version, 2);
        assert_eq!(store.list_versions(&id).unwrap().len(), 2);
        assert!(store.read_file(&id, 3, "index.html").unwrap().is_none());
        assert_eq!(store.events_after(seq, 100).unwrap(), vec![]);
    }

    #[test]
    fn a_restore_records_its_source_and_only_unchanged_files_as_carried() {
        let (_d, store) = store();
        let id = two_versions(&store);
        let seq = store.events_after(0, 100).unwrap().last().unwrap().seq;
        let (_, v) = store.restore_version(DAEMON, &id, 1, 2, None).unwrap();
        assert_eq!(v.n, 3);
        let rows = store.events_after(seq, 100).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].kind, "version.publish");
        let body: serde_json::Value = serde_json::from_str(&rows[0].body).unwrap();
        assert_eq!(body["n"], 3);
        assert_eq!(body["restored_from"], 1);
        assert_eq!(body["label"], "Restored v1");
        assert_eq!(body["note"], "Restored version 1");
        assert_eq!(
            body["carried"],
            serde_json::json!(["a.css", "clax.json"]),
            "b.css and index.html differ from version 2"
        );
        let files: Vec<&String> = body["files"].as_object().unwrap().keys().collect();
        assert_eq!(files, ["a.css", "b.css", "clax.json", "index.html"]);
    }

    /// Restore and fork copy history as it is: an `icon.svg` an older build
    /// took, which the icon rules now refuse, comes back unchanged, since
    /// neither runs a publish's checks on the files it copies.
    #[test]
    fn restore_and_fork_carry_an_icon_the_rules_now_refuse_unchanged() {
        let (_d, store) = store();
        let old = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><script>x()</script></svg>"#;
        assert!(clax_core::icon::problem(old.as_bytes()).is_some());
        use clax_core::publish::{DecodedFile, FileChange};
        let mut v1 = publish(&[("index.html", Some("v1"))], None);
        v1.files.insert(
            "icon.svg".into(),
            FileChange::Put(DecodedFile {
                bytes: old.as_bytes().to_vec(),
                content_type: "image/svg+xml".into(),
            }),
        );
        let (a, _) = store.create_artifact(DAEMON, v1, None).unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v2")), ("icon.svg", None)], Some(1)),
                None,
            )
            .unwrap();
        let (_, v3) = store.restore_version(DAEMON, &id, 1, 2, None).unwrap();
        assert_eq!(v3.n, 3);
        let (bytes, _) = store.read_file(&id, 3, "icon.svg").unwrap().unwrap();
        assert_eq!(bytes, old.as_bytes());
        let (fork, _) = store
            .fork_artifact(DAEMON, &id, Some(1), None, None)
            .unwrap();
        let fork = clax_core::ArtifactId::parse(&fork.id).unwrap();
        let (bytes, _) = store.read_file(&fork, 1, "icon.svg").unwrap().unwrap();
        assert_eq!(bytes, old.as_bytes());
    }

    #[test]
    fn a_publish_records_no_source_version() {
        let (_d, store) = store();
        two_versions(&store);
        let last = store.events_after(0, 100).unwrap().pop().unwrap();
        let body: serde_json::Value = serde_json::from_str(&last.body).unwrap();
        assert_eq!(body["carried"], serde_json::json!(["a.css", "clax.json"]));
        assert!(body.get("restored_from").is_none(), "{body}");
    }

    #[test]
    fn a_publish_after_a_restore_carries_the_restored_files() {
        let (_d, store) = store();
        let id = two_versions(&store);
        store.restore_version(DAEMON, &id, 1, 2, None).unwrap();
        let (_, v4) = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v4"))], Some(3)),
                None,
            )
            .unwrap();
        assert_eq!(v4.n, 4);
        let read = |n: u32, path: &str| {
            let (bytes, _) = store.read_file(&id, n, path).unwrap().unwrap();
            String::from_utf8(bytes).unwrap()
        };
        assert_eq!(read(4, "index.html"), "v4");
        assert_eq!(read(4, "a.css"), "a");
        assert_eq!(read(4, "b.css"), "b", "version 1's b.css, restored in 3");
        assert_eq!(read(3, "index.html"), "v1", "version 1's index.html");
    }

    #[test]
    fn zero_version_rows_are_hidden() {
        let (_d, store) = store();
        let id = clax_core::ArtifactId::generate();
        store
            .with_write(|c| {
                c.execute(
                    "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version)
                     VALUES (?1, 'x', 'a', 'a', 0, 1)",
                    rusqlite::params![id.as_str()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(store.get_artifact(&id).unwrap().is_none());
        assert!(store.list_artifacts().unwrap().is_empty());
    }

    #[test]
    fn a_put_over_a_hidden_path_drops_it_where_a_visible_one_is_refused() {
        let (_d, store) = store();
        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(
                    &[
                        ("index.html", Some("v1")),
                        ("Name.js", Some("1")),
                        ("dir/b.css", Some("2")),
                        ("keep.css", Some("3")),
                    ],
                    None,
                ),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let puts: &[(&str, Option<&str>)] = &[
            ("index.html", Some("v2")),
            ("name.js", Some("4")),
            ("dir", Some("5")),
        ];
        // Visible, each collision is refused, and nothing is written.
        let e = store
            .publish_version(DAEMON, &id, publish(puts, Some(1)), None)
            .unwrap_err();
        assert!(
            matches!(
                e,
                clax_core::CoreError::Invalid {
                    code: "invalid_path",
                    ..
                }
            ),
            "{e:?}"
        );
        // Hidden from the publisher, the colliding paths are dropped as a
        // remove would drop them; the rest are carried.
        let mut p = publish(puts, Some(1));
        p.hidden = vec!["Name.js".into(), "dir/b.css".into(), "keep.css".into()];
        let (_, v) = store.publish_version(DAEMON, &id, p, None).unwrap();
        let files: Vec<&String> = v.files.keys().collect();
        assert_eq!(
            files,
            ["clax.json", "dir", "index.html", "keep.css", "name.js"]
        );
    }

    #[test]
    fn colliding_paths_are_rejected() {
        let (_d, store) = store();
        for (a, b) in [("a", "a/b.js"), ("App.js", "app.js")] {
            let e = store
                .create_artifact(
                    DAEMON,
                    publish(
                        &[("index.html", Some("x")), (a, Some("1")), (b, Some("2"))],
                        None,
                    ),
                    None,
                )
                .unwrap_err();
            assert!(matches!(
                e,
                clax_core::CoreError::Invalid {
                    code: "invalid_path",
                    ..
                }
            ));
        }
        assert!(store.list_artifacts().unwrap().is_empty());
        let rows: i64 = store
            .with_read(|c| Ok(c.query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(rows, 0, "a rejected create leaves no artifact row");

        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(&[("index.html", Some("v1")), ("a", Some("1"))], None),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let e = store
            .publish_version(
                DAEMON,
                &id,
                publish(
                    &[("index.html", Some("v2")), ("a/b.js", Some("2"))],
                    Some(1),
                ),
                None,
            )
            .unwrap_err();
        assert!(matches!(
            e,
            clax_core::CoreError::Invalid {
                code: "invalid_path",
                ..
            }
        ));
        let e = store
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("v2")), ("A", Some("2"))], Some(1)),
                None,
            )
            .unwrap_err();
        assert!(matches!(
            e,
            clax_core::CoreError::Invalid {
                code: "invalid_path",
                ..
            }
        ));
        assert!(!store.home().version_dir(&id, 2).exists());
    }

    #[test]
    fn concurrent_publishes_with_same_if_version_yield_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        let store = std::sync::Arc::new(Store::open(&home).unwrap());
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let handles: Vec<_> = ["left", "right"]
            .into_iter()
            .map(|body| {
                let store = store.clone();
                let id = id.clone();
                std::thread::spawn(move || {
                    let r = store.publish_version(
                        DAEMON,
                        &id,
                        publish(&[("index.html", Some(body))], Some(1)),
                        None,
                    );
                    (body, r)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let wins: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
        assert_eq!(wins.len(), 1);
        for (_, r) in &results {
            if let Err(e) = r {
                assert!(matches!(e, clax_core::CoreError::Conflict { .. }));
            }
        }
        let winner = wins[0].0;
        let vdir = store.home().version_dir(&id, 2);
        assert_eq!(
            std::fs::read_to_string(vdir.join("index.html")).unwrap(),
            winner
        );
        assert_eq!(store.get_artifact(&id).unwrap().unwrap().current_version, 2);
        let leftovers: Vec<_> = std::fs::read_dir(vdir.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        // Only the winner's version is recorded.
        let published: Vec<serde_json::Value> = store
            .events_after(0, 100)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "version.publish")
            .map(|e| serde_json::from_str::<serde_json::Value>(&e.body).unwrap()["n"].clone())
            .collect();
        assert_eq!(published, [1, 2]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reads_keep_running_while_publishes_of_one_artifact_wait_for_its_content_lock() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        // The pool's workers: one connection has none to hold.
        let (_d, st) = crate::test_util::pool_store();
        crate::test_util::patient_writer(&st);
        let st = Arc::new(st);
        let (a, _) = st
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        // Another process holds the write lock: the first publish waits on
        // it holding the artifact's content lock, the rest for that lock.
        let other = rusqlite::Connection::open(st.home().db_path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let n = super::super::exec::reader_count() + 2;
        let started = Arc::new(AtomicUsize::new(0));
        let publishes: Vec<_> = (0..n)
            .map(|i| {
                let (st, started, id) = (st.clone(), started.clone(), id.clone());
                tokio::spawn(async move {
                    st.call(move |s| {
                        started.fetch_add(1, Ordering::SeqCst);
                        let body = format!("v2 from {i}");
                        s.publish_version(
                            DAEMON,
                            &id,
                            publish(&[("index.html", Some(&body))], Some(1)),
                            None,
                        )
                    })
                    .await
                })
            })
            .collect();
        // More publishes than base workers all start: those waiting for the
        // content lock do not hold the workers reads need. The write lock
        // is held until the read is answered, so the read runs beside them.
        crate::test_util::until(
            "every publish started (those waiting for the content lock hold no worker reads need)",
            || started.load(Ordering::SeqCst) == n,
        )
        .await;
        let read = crate::test_util::within(
            "the read behind the waiting publishes",
            st.call(|s| s.integrity_check()),
        )
        .await;
        assert_eq!(read.unwrap(), "ok");
        other.execute_batch("COMMIT").unwrap();
        let mut wins = 0;
        for p in publishes {
            match p.await.unwrap() {
                Ok(_) => wins += 1,
                Err(e) => assert!(matches!(e, clax_core::CoreError::Conflict { .. }), "{e:?}"),
            }
        }
        assert_eq!(wins, 1);
    }

    #[test]
    fn a_stray_version_directory_refuses_the_publish_and_records_nothing() {
        // The home's files: a stray directory is theirs.
        let (_d, store) = crate::test_util::pool_store();
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let seq = store.events_after(0, 100).unwrap().last().unwrap().seq;
        // A directory in version 2's place makes the content write, before
        // the transaction, fail.
        let vdir = store.home().version_dir(&id, 2);
        std::fs::create_dir_all(&vdir).unwrap();
        std::fs::write(vdir.join("stray"), "x").unwrap();
        assert!(
            store
                .publish_version(
                    DAEMON,
                    &id,
                    publish(&[("index.html", Some("v2"))], Some(1)),
                    None
                )
                .is_err()
        );
        assert_eq!(store.events_after(seq, 100).unwrap(), vec![]);
        assert_eq!(store.get_artifact(&id).unwrap().unwrap().current_version, 1);
        assert!(vdir.join("stray").exists(), "the stray is left for doctor");
    }

    #[test]
    fn a_transaction_failing_after_the_content_write_removes_the_content() {
        let (_d, store) = store();
        let (a, v1) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let seq = store.events_after(0, 100).unwrap().last().unwrap().seq;
        let p = publish(&[("index.html", Some("v2"))], Some(1));
        let e = store
            .write_version_then(DAEMON, &id, 1, &p, &v1.files, None, |_, n| {
                // The content is written by the time the transaction runs.
                assert!(crate::test_util::content_version_exists(&store, &id, n));
                Err::<(), _>(clax_core::CoreError::invalid("refused", "refused"))
            })
            .unwrap_err();
        assert!(matches!(
            e,
            clax_core::CoreError::Invalid {
                code: "refused",
                ..
            }
        ));
        assert!(!crate::test_util::content_version_exists(&store, &id, 2));
        assert_eq!(store.events_after(seq, 100).unwrap(), vec![]);
        // Nothing left blocks the next publish of version 2.
        store.publish_version(DAEMON, &id, p, None).unwrap();
        assert_eq!(
            store.read_file(&id, 2, "index.html").unwrap().unwrap().0,
            b"v2"
        );
    }

    #[test]
    fn a_store_keeps_its_content_in_the_content_store_it_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        let content = std::sync::Arc::new(clax_core::content::memory::MemContent::new());
        let store = Store::open(&home).unwrap().with_content(content.clone());
        let (a, _) = store
            .create_artifact(
                DAEMON,
                publish(&[("index.html", Some("v1")), ("app.js", Some("one"))], None),
                None,
            )
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let (_, v2) = clax_core::content::wait(store.publish_version_async(
            DAEMON,
            &id,
            publish(&[("index.html", Some("v2"))], Some(1)),
            None,
        ))
        .unwrap();
        assert_eq!(
            v2.files.keys().collect::<Vec<_>>(),
            ["app.js", "clax.json", "index.html"]
        );
        assert_eq!(
            store.read_file(&id, 2, "app.js").unwrap().unwrap().0,
            b"one"
        );
        assert_eq!(
            store.read_file(&id, 2, "index.html").unwrap().unwrap().0,
            b"v2"
        );
        assert_eq!(
            store.read_file(&id, 1, "index.html").unwrap().unwrap().0,
            b"v1"
        );
        let asset = store.add_asset(DAEMON, &id, "image/png", b"png").unwrap();
        assert_eq!(store.read_asset(&id, &asset.id).unwrap().unwrap().1, b"png");
        assert_eq!(content.versions(), [(a.id.clone(), 1), (a.id.clone(), 2)]);
        assert_eq!(content.asset_count(), 1);
        assert!(!home.artifact_dir(&id).exists(), "nothing under the home");
        store.delete_asset(DAEMON, &id, &asset.id).unwrap();
        assert_eq!(content.asset_count(), 0);
        store.delete_artifact(DAEMON, &id).unwrap();
        assert!(content.versions().is_empty());
    }

    /// A content store in memory that keeps the metadata of each write.
    #[derive(Default)]
    struct Recording {
        inner: clax_core::content::memory::MemContent,
        metas: std::sync::Mutex<Vec<(u32, clax_core::content::VersionMeta)>>,
    }

    #[async_trait::async_trait]
    impl clax_core::content::ContentStore for Recording {
        async fn read_file(
            &self,
            id: &clax_core::ArtifactId,
            n: u32,
            path: &str,
        ) -> clax_core::Result<Option<Vec<u8>>> {
            self.inner.read_file(id, n, path).await
        }
        async fn write_version(
            &self,
            id: &clax_core::ArtifactId,
            n: u32,
            write: &clax_core::content::VersionWrite<'_>,
        ) -> clax_core::Result<()> {
            self.metas.lock().unwrap().push((n, write.meta.clone()));
            self.inner.write_version(id, n, write).await
        }
        async fn remove_version(
            &self,
            id: &clax_core::ArtifactId,
            n: u32,
        ) -> clax_core::Result<()> {
            self.inner.remove_version(id, n).await
        }
        async fn delete_artifact(&self, id: &clax_core::ArtifactId) -> clax_core::Result<()> {
            self.inner.delete_artifact(id).await
        }
        async fn put_asset(
            &self,
            key: &clax_core::content::AssetKey,
            bytes: &[u8],
        ) -> clax_core::Result<()> {
            self.inner.put_asset(key, bytes).await
        }
        async fn read_asset(
            &self,
            key: &clax_core::content::AssetKey,
        ) -> clax_core::Result<Option<Vec<u8>>> {
            self.inner.read_asset(key).await
        }
        async fn delete_asset(&self, key: &clax_core::content::AssetKey) -> clax_core::Result<()> {
            self.inner.delete_asset(key).await
        }
    }

    #[test]
    fn a_version_write_names_its_publisher_agent_and_note() {
        use clax_core::content::VersionMeta;
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        let content = std::sync::Arc::new(Recording::default());
        let store = Store::open(&home).unwrap().with_content(content.clone());
        // The owner, before they have an identity: no person.
        let (a, _) = store
            .create_artifact(DAEMON, publish(&[("index.html", Some("v1"))], None), None)
            .unwrap();
        let id = clax_core::ArtifactId::parse(&a.id).unwrap();
        let owner = store.set_owner_name("Alex", false).unwrap();
        let session = store
            .register_session(
                DAEMON,
                crate::RegisterSession {
                    harness: "claude".into(),
                    cwd: "/w/web".into(),
                    repo: Some("web".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut p = publish(&[("index.html", Some("v2"))], Some(1));
        p.note = Some("Tighter layout".into());
        store
            .publish_version(DAEMON, &id, p, Some(&session.id))
            .unwrap();
        let rae = store
            .upsert_viewer(&clax_core::new_ulid(), Some("Rae"))
            .unwrap();
        let mut p = publish(&[("index.html", Some("v3"))], Some(2));
        p.person = Some(rae.public_id.clone());
        store.publish_version(DAEMON, &id, p, None).unwrap();
        assert_eq!(
            *content.metas.lock().unwrap(),
            [
                (1, VersionMeta::default()),
                (
                    2,
                    VersionMeta {
                        person: Some(owner.public_id.clone()),
                        person_name: Some("Alex".into()),
                        agent: session.name.clone(),
                        note: Some("Tighter layout".into()),
                        step: None,
                    }
                ),
                (
                    3,
                    VersionMeta {
                        person: Some(rae.public_id.clone()),
                        person_name: Some("Rae".into()),
                        agent: None,
                        note: None,
                        step: None,
                    }
                ),
            ]
        );
        assert!(session.name.is_some(), "a registered agent is named");
    }

    fn one_version(store: &Store) -> clax_core::ArtifactId {
        let p = clax_core::publish::validate(
            serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap();
        clax_core::ArtifactId::parse(&store.create_artifact(DAEMON, p, None).unwrap().0.id).unwrap()
    }

    #[test]
    fn corrupt_deleted_artifact_with_threads_and_watches_is_cleared() {
        let (_d, store) = store();
        let aid = one_version(&store);
        let session = crate::test_util::session(&store, "claude", "h1");
        store.watch(DAEMON, &session, &aid, true).unwrap();
        let t = store
            .create_thread(
                DAEMON,
                &aid,
                crate::NewThread {
                    author_public_id: None,
                    version_n: 1,
                    anchor: crate::test_util::anchor(),
                    author_name: "Alex".into(),
                    body: "x".into(),
                    clip: None,
                    via_page: false,
                },
            )
            .unwrap();
        store
            .with_write(|c| {
                c.execute(
                    "INSERT INTO feedback (id, thread_id, comment_id, target_session_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![clax_core::new_ulid(), t.id, t.comments[0].id, session, store.now()],
                )?;
                Ok(())
            })
            .unwrap();
        store.delete_artifact(DAEMON, &aid).unwrap();
        store
            .with_write(|c| {
                c.execute(
                    "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
                    [aid.as_str()],
                )?;
                c.execute(
                    "INSERT INTO docs (artifact_id, path, collection, json, version, updated_at)
                     VALUES (?1, 't/1', 't', '{}', 1, 'x')",
                    [aid.as_str()],
                )?;
                c.execute(
                    "INSERT INTO leases (artifact_id, path, holder, expires_at) VALUES (?1, 't/1', 'h', 'x')",
                    [aid.as_str()],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.delete_corrupt_deleted_rows().unwrap(), 1);
        for table in [
            "feedback",
            "comments",
            "threads",
            "watches",
            "docs",
            "leases",
            "artifacts",
        ] {
            let n: i64 = store
                .with_read(|c| {
                    Ok(c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
                })
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
    }

    #[test]
    fn stray_version_dirs_finds_staging_and_future_versions_only() {
        let (_d, store) = store();
        let id = one_version(&store);
        assert!(store.stray_version_dirs().unwrap().is_empty());
        let versions = store.home().artifact_dir(&id).join("versions");
        std::fs::create_dir_all(versions.join(".tmp-x")).unwrap();
        std::fs::create_dir_all(versions.join("99")).unwrap();
        std::fs::create_dir_all(versions.join("notes")).unwrap();
        assert_eq!(
            store.stray_version_dirs().unwrap(),
            vec![versions.join(".tmp-x"), versions.join("99")]
        );
    }

    #[test]
    fn zero_version_artifacts_are_listed_and_deleted_but_deleted_ones_are_not() {
        let (_d, store) = store();
        let live = one_version(&store);
        store
            .with_write(|c| {
                c.execute(
                    "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version)
                     VALUES ('zzzzzzzzzzzz', 'z', 'x', 'x', 0, '1')",
                    [],
                )?;
                c.execute(
                    "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version, deleted_at)
                     VALUES ('yyyyyyyyyyyy', 'y', 'x', 'x', 0, '1', 'x')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store.zero_version_artifacts().unwrap(),
            vec!["zzzzzzzzzzzz"]
        );
        assert_eq!(store.delete_zero_version_artifacts().unwrap(), 1);
        assert!(store.zero_version_artifacts().unwrap().is_empty());
        assert!(store.get_artifact(&live).unwrap().is_some());
        assert_eq!(store.delete_zero_version_artifacts().unwrap(), 0);
    }

    /// A live page whose first snapshot never landed keeps the rows its
    /// creation made: a scope watch, a merged-page record, and an asset
    /// with its page authors. They go with it.
    #[test]
    fn a_zero_version_page_goes_with_its_watches_and_page_rows() {
        let (_d, store) = store();
        let sid = crate::test_util::session(&store, "claude", "h1");
        store
            .with_write(|c| {
                c.execute_batch(&format!(
                    "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version, kind)
                         VALUES ('zzzzzzzzzzzz', 'z', 'x', 'x', 0, '1', 'live');
                     INSERT INTO live_pages (artifact_id, origin, path, created_at)
                         VALUES ('zzzzzzzzzzzz', 'https://a.example', '/', 'x');
                     INSERT INTO live_merged_pages (artifact_id, origin, path, merged_at)
                         VALUES ('zzzzzzzzzzzz', 'https://a.example', '/old', 'x');
                     INSERT INTO watches (session_id, artifact_id, replies_armed, created_at, source)
                         VALUES ('{sid}', 'zzzzzzzzzzzz', 1, 'x', 'scope');
                     INSERT INTO assets (id, artifact_id, content_type, size, ext, created_at)
                         VALUES ('as1', 'zzzzzzzzzzzz', 'image/png', 1, 'png', 'x');
                     INSERT INTO page_authors (kind, id, author) VALUES ('asset', 'zzzzzzzzzzzz/as1', '*owner');"
                ))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.delete_zero_version_artifacts().unwrap(), 1);
        let left: i64 = store
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT COUNT(*) FROM artifacts) + (SELECT COUNT(*) FROM watches)
                        + (SELECT COUNT(*) FROM live_merged_pages) + (SELECT COUNT(*) FROM assets)
                        + (SELECT COUNT(*) FROM page_authors)",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn only_corrupt_rows_of_deleted_artifacts_are_deleted() {
        let (_d, store) = store();
        let live = one_version(&store);
        let gone_caps = one_version(&store);
        let gone_files = one_version(&store);
        store.delete_artifact(DAEMON, &gone_caps).unwrap();
        store.delete_artifact(DAEMON, &gone_files).unwrap();
        store
            .with_write(|c| {
                c.execute(
                    "UPDATE artifacts SET capabilities_json = 'nope' WHERE id IN (?1, ?2)",
                    [live.as_str(), gone_caps.as_str()],
                )?;
                c.execute(
                    "UPDATE versions SET files_json = 'nope' WHERE artifact_id = ?1",
                    [gone_files.as_str()],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.corrupt_rows().unwrap().len(), 3);
        assert_eq!(store.delete_corrupt_deleted_rows().unwrap(), 2);
        let left = store.corrupt_rows().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].artifact_id, live.as_str());
        assert_eq!(store.delete_corrupt_deleted_rows().unwrap(), 0);
    }

    #[test]
    fn corrupt_artifact_and_version_rows_of_one_deleted_artifact_clear_together() {
        let (_d, store) = store();
        let gone = one_version(&store);
        store.delete_artifact(DAEMON, &gone).unwrap();
        store
            .with_write(|c| {
                c.execute(
                    "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
                    [gone.as_str()],
                )?;
                c.execute(
                    "UPDATE versions SET files_json = 'nope' WHERE artifact_id = ?1",
                    [gone.as_str()],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.corrupt_rows().unwrap().len(), 2);
        store.delete_corrupt_deleted_rows().unwrap();
        assert!(store.corrupt_rows().unwrap().is_empty());
    }
}
