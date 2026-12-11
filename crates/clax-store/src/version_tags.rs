//! Per-artifact version tags (migration 72, [`clax_core::version_tags`]):
//! lightweight freeform labels attached to specific versions of an artifact.
//! Uniqueness is case-insensitive per `(artifact_id, version_n, fold)`,
//! preserving the first display spelling and author (`person`, `NULL` for the
//! owner, public ID for a connected person or their agent).
//!
//! Each change that alters the version's tag set is recorded as
//! `version.tags` ([`AuditKind::VersionTags`]).

use super::Store;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::model::Version;
use clax_core::version_tags::{MAX_VERSION_TAGS, check_tag, check_tag_list, fold};
use clax_core::visibility::OWNER;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, HashMap};

/// Reads every version tag of an artifact in `(version_n, fold, tag)` order,
/// served by the covering index `version_tags_by_artifact`.
pub(crate) const VERSION_TAGS_OF_ARTIFACT_SQL: &str =
    "SELECT version_n, tag, person FROM version_tags
     WHERE artifact_id = ?1
     ORDER BY version_n, fold, tag";

/// Reads every version tag of one version in `(fold, tag)` order, served by
/// the covering index `version_tags_by_artifact`.
pub(crate) const VERSION_TAGS_OF_VERSION_SQL: &str = "SELECT tag, person FROM version_tags
     WHERE artifact_id = ?1 AND version_n = ?2
     ORDER BY fold, tag";

/// A change to the tags a version carries.
#[derive(Clone, Debug)]
pub enum VersionTagEdit {
    /// Replace the version's tags with exactly these (`[]` clears).
    Replace(Vec<String>),
    /// Add `add` (keeping existing tags with the same folded key), then remove
    /// `remove` (ignoring tags not carried).
    Change {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

/// The outcome of [`Store::edit_version_tags`], carrying both tag display
/// names and their authors so route handlers can compute caller-visible tags
/// and `changed` without leaking unapproved authors' tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionTagsEditResult {
    /// `(tag, person)` before the edit, sorted by `(fold, tag)`.
    pub before: Vec<(String, Option<String>)>,
    /// `(tag, person)` after the edit, sorted by `(fold, tag)`.
    pub after: Vec<(String, Option<String>)>,
    /// Display names added by this edit, sorted by `(fold, tag)`.
    pub added: Vec<String>,
    /// Display names removed by this edit, sorted by `(fold, tag)`.
    pub removed: Vec<String>,
    /// Whether the stored tag set changed.
    pub changed: bool,
}

/// Normalises an author token for storage in `version_tags.person`: `None`
/// for the owner (`None` or `*owner`), else `Some(public_id)`.
fn store_person(person: Option<&str>) -> Option<String> {
    person.filter(|p| *p != OWNER).map(str::to_string)
}

/// Loaded tag strings together with each tag's author (`None` for the owner).
pub(crate) type LoadedVersionTags = (Vec<String>, BTreeMap<String, Option<String>>);

/// Loads `(tags, authors_by_tag)` for one version `(aid, n)`.
pub(crate) fn load_tags_for_version(
    c: &Connection,
    aid: &str,
    n: u32,
) -> Result<LoadedVersionTags> {
    let mut stmt = c.prepare_cached(VERSION_TAGS_OF_VERSION_SQL)?;
    let rows = stmt.query_map(params![aid, n], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })?;
    let mut tags = Vec::new();
    let mut authors = BTreeMap::new();
    for row in rows {
        let (tag, person) = row?;
        authors.insert(tag.clone(), person);
        tags.push(tag);
    }
    Ok((tags, authors))
}

/// Loads `(tags, authors_by_tag)` for every version of artifact `aid` in one
/// query.
pub(crate) fn load_tags_for_artifact(
    c: &Connection,
    aid: &str,
) -> Result<HashMap<u32, LoadedVersionTags>> {
    let mut stmt = c.prepare_cached(VERSION_TAGS_OF_ARTIFACT_SQL)?;
    let rows = stmt.query_map(params![aid], |r| {
        Ok((
            r.get::<_, u32>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut by_version: HashMap<u32, LoadedVersionTags> = HashMap::new();
    for row in rows {
        let (n, tag, person) = row?;
        let entry = by_version.entry(n).or_default();
        entry.1.insert(tag.clone(), person);
        entry.0.push(tag);
    }
    Ok(by_version)
}

/// Hydrates `v.tags` and `v.authors.tags` on `versions` (all belonging to
/// `aid`). Uses one query regardless of version count.
pub(crate) fn fill_version_tags(c: &Connection, aid: &str, versions: &mut [Version]) -> Result<()> {
    match versions {
        [] => Ok(()),
        [v] => {
            let (tags, authors) = load_tags_for_version(c, aid, v.n)?;
            v.tags = tags;
            v.authors.tags = authors;
            Ok(())
        }
        many => {
            let mut by_n = load_tags_for_artifact(c, aid)?;
            for v in many {
                if let Some((tags, authors)) = by_n.remove(&v.n) {
                    v.tags = tags;
                    v.authors.tags = authors;
                } else {
                    v.tags.clear();
                    v.authors.tags.clear();
                }
            }
            Ok(())
        }
    }
}

/// Inserts validated `tags` for `(aid, n)` inside an open publish transaction.
pub(crate) fn insert_version_tags_in(
    c: &Connection,
    aid: &str,
    n: u32,
    tags: &[String],
    person: Option<&str>,
    now: &str,
) -> Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let author = store_person(person);
    let mut ins = c.prepare_cached(
        "INSERT OR IGNORE INTO version_tags (artifact_id, version_n, tag, fold, person, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for tag in tags {
        ins.execute(params![aid, n, tag, fold(tag), author, now])?;
    }
    Ok(())
}

/// Verifies live artifact `aid` and version `n` both exist on `c`.
fn require_live_version(c: &Connection, aid: &str, n: u32) -> Result<()> {
    if super::artifacts::live_artifact_in(c, aid)?.is_none() {
        return Err(CoreError::NotFound);
    }
    let exists: Option<i64> = c
        .prepare_cached("SELECT 1 FROM versions WHERE artifact_id = ?1 AND n = ?2")?
        .query_row(params![aid, n], |r| r.get(0))
        .optional()?;
    if exists.is_none() {
        return Err(CoreError::NotFound);
    }
    Ok(())
}

/// Deduplicates `raw` validated tags by `fold`, preserving first spelling.
fn check_each(raw: &[String]) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for item in raw {
        let tag = check_tag(item)?;
        let key = fold(&tag);
        if !out.iter().any(|(k, _)| k == &key) {
            out.push((key, tag));
        }
    }
    Ok(out)
}

impl Store {
    /// Lists `(tag, person)` carried by version `n` of live artifact `aid`,
    /// ordered by `(fold, tag)`.
    ///
    /// # Errors
    /// `NotFound` when the artifact or version does not exist.
    pub fn list_version_tags(
        &self,
        aid: &ArtifactId,
        n: u32,
    ) -> Result<Vec<(String, Option<String>)>> {
        self.with_read(|c| {
            require_live_version(c, aid.as_str(), n)?;
            let mut stmt = c.prepare_cached(VERSION_TAGS_OF_VERSION_SQL)?;
            let rows = stmt.query_map(params![aid.as_str(), n], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Edits the tags on version `n` of live artifact `aid` as `edit` says,
    /// attributing newly added tags to `person` (`None` for the owner).
    /// Existing rows whose folded key stays present keep their original display
    /// spelling, `person`, and `created_at`. When the tag set changes, records
    /// `AuditKind::VersionTags` (`version.tags`) under `ctx`.
    ///
    /// # Errors
    /// `NotFound` when the artifact or version does not exist; `invalid_tag`
    /// for bad tag text; `too_many_tags` when the resulting set exceeds
    /// [`MAX_VERSION_TAGS`].
    pub fn edit_version_tags(
        &self,
        ctx: &AuditCtx,
        aid: &ArtifactId,
        n: u32,
        person: Option<&str>,
        edit: &VersionTagEdit,
    ) -> Result<VersionTagsEditResult> {
        enum ValidatedEdit {
            Replace(Vec<(String, String)>),
            Change {
                add: Vec<(String, String)>,
                remove: Vec<String>,
            },
        }
        let validated = match edit {
            VersionTagEdit::Replace(list) => {
                let tags = check_tag_list(list)?;
                ValidatedEdit::Replace(tags.into_iter().map(|t| (fold(&t), t)).collect())
            }
            VersionTagEdit::Change { add, remove } => {
                let add = check_each(add)?;
                let remove = check_each(remove)?.into_iter().map(|(k, _)| k).collect();
                ValidatedEdit::Change { add, remove }
            }
        };
        let author = store_person(person);
        self.with_tx(|tx| {
            require_live_version(tx, aid.as_str(), n)?;
            let mut existing: BTreeMap<String, (String, Option<String>, String)> = BTreeMap::new();
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT fold, tag, person, created_at FROM version_tags
                     WHERE artifact_id = ?1 AND version_n = ?2
                     ORDER BY fold, tag",
                )?;
                let rows = stmt.query_map(params![aid.as_str(), n], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?;
                for row in rows {
                    let (key, tag, p, at) = row?;
                    existing.insert(key, (tag, p, at));
                }
            }
            let now = self.now();
            let next: BTreeMap<String, (String, Option<String>, String)> = match &validated {
                ValidatedEdit::Replace(want) => {
                    let mut m = BTreeMap::new();
                    for (key, tag) in want {
                        if let Some(prev) = existing.get(key) {
                            m.insert(key.clone(), prev.clone());
                        } else {
                            m.insert(key.clone(), (tag.clone(), author.clone(), now.clone()));
                        }
                    }
                    m
                }
                ValidatedEdit::Change { add, remove } => {
                    let mut m = existing.clone();
                    for (key, tag) in add {
                        m.entry(key.clone())
                            .or_insert_with(|| (tag.clone(), author.clone(), now.clone()));
                    }
                    for key in remove {
                        m.remove(key);
                    }
                    m
                }
            };
            if next.len() > MAX_VERSION_TAGS {
                return Err(CoreError::invalid(
                    "too_many_tags",
                    format!("a version carries at most {MAX_VERSION_TAGS} tags"),
                ));
            }
            let before: Vec<(String, Option<String>)> = existing
                .values()
                .map(|(tag, p, _)| (tag.clone(), p.clone()))
                .collect();
            let after: Vec<(String, Option<String>)> = next
                .values()
                .map(|(tag, p, _)| (tag.clone(), p.clone()))
                .collect();
            let added: Vec<String> = next
                .iter()
                .filter(|(k, _)| !existing.contains_key(*k))
                .map(|(_, (tag, _, _))| tag.clone())
                .collect();
            let removed: Vec<String> = existing
                .iter()
                .filter(|(k, _)| !next.contains_key(*k))
                .map(|(_, (tag, _, _))| tag.clone())
                .collect();
            let changed = !added.is_empty() || !removed.is_empty();
            if changed {
                let mut del = tx.prepare_cached(
                    "DELETE FROM version_tags
                     WHERE artifact_id = ?1 AND version_n = ?2 AND fold = ?3",
                )?;
                for key in existing.keys() {
                    if !next.contains_key(key) {
                        del.execute(params![aid.as_str(), n, key])?;
                    }
                }
                let mut ins = tx.prepare_cached(
                    "INSERT INTO version_tags
                     (artifact_id, version_n, tag, fold, person, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                for (key, (tag, p, at)) in &next {
                    if !existing.contains_key(key) {
                        ins.execute(params![aid.as_str(), n, tag, key, p, at])?;
                    }
                }
                let after_names: Vec<&str> = after.iter().map(|(t, _)| t.as_str()).collect();
                let mut rec = AuditRecord::new(AuditKind::VersionTags, now)
                    .with("n", n)
                    .with("tags", after_names)
                    .with("added", added.as_slice())
                    .with("removed", removed.as_slice());
                rec.ids.artifact = Some(aid.as_str().to_string());
                self.record_audit(tx, ctx, rec)?;
            }
            Ok(VersionTagsEditResult {
                before,
                after,
                added,
                removed,
                changed,
            })
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::store;
    use clax_core::audit::AuditCtx;
    use clax_core::publish::{Encoding, FileInput, PublishRequest, validate};
    use std::collections::BTreeMap;

    const DAEMON: &AuditCtx = &AuditCtx::DAEMON;

    fn publish_req(title: Option<&str>, html: &str, tags: &[&str]) -> PublishRequest {
        let mut files = BTreeMap::new();
        files.insert(
            "index.html".into(),
            Some(FileInput {
                content: html.into(),
                encoding: Encoding::Utf8,
                content_type: None,
            }),
        );
        PublishRequest {
            title: title.map(str::to_string),
            files,
            contract: Some("clax@1.0".into()),
            version_tags: tags.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn crud_case_folding_authorship_and_audit() {
        let (_dir, st) = store();
        let (a, v1) = st
            .create_artifact(
                DAEMON,
                validate(publish_req(Some("Deck"), "<h1>v1</h1>", &["v1.0", "Demo"])).unwrap(),
                None,
            )
            .unwrap();
        let aid = ArtifactId::parse(&a.id).unwrap();
        assert_eq!(v1.tags, ["Demo", "v1.0"]);
        assert_eq!(v1.authors.tags.get("Demo"), Some(&None));

        // get_version and list_versions hydrate tags and authors.
        let got = st.get_version(&aid, 1).unwrap().unwrap();
        assert_eq!(got.tags, ["Demo", "v1.0"]);
        let listed = st.list_versions(&aid).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].tags, ["Demo", "v1.0"]);

        // Person u_sam adds a tag; re-adding "demo" in another case preserves
        // the owner's original spelling and authorship.
        let res = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                Some("u_sam"),
                &VersionTagEdit::Change {
                    add: s(&["demo", "Approved"]),
                    remove: vec![],
                },
            )
            .unwrap();
        assert!(res.changed);
        assert_eq!(res.added, ["Approved"]);
        assert!(res.removed.is_empty());
        assert_eq!(
            res.after,
            vec![
                ("Approved".into(), Some("u_sam".into())),
                ("Demo".into(), None),
                ("v1.0".into(), None),
            ]
        );

        // Idempotent add produces changed = false and writes no new audit row.
        let seq_before = st.events_after(0, 100).unwrap().last().unwrap().seq;
        let noop = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                Some("u_other"),
                &VersionTagEdit::Change {
                    add: s(&["APPROVED"]),
                    remove: vec![],
                },
            )
            .unwrap();
        assert!(!noop.changed);
        assert_eq!(
            st.events_after(0, 100).unwrap().last().unwrap().seq,
            seq_before
        );

        // Replace keeps authorship of retained tags and attributes only new ones.
        let replaced = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                Some("u_other"),
                &VersionTagEdit::Replace(s(&["approved", "rc1"])),
            )
            .unwrap();
        assert!(replaced.changed);
        assert_eq!(replaced.added, ["rc1"]);
        assert_eq!(replaced.removed, ["Demo", "v1.0"]);
        assert_eq!(
            replaced.after,
            vec![
                ("Approved".into(), Some("u_sam".into())),
                ("rc1".into(), Some("u_other".into())),
            ]
        );

        // Verify the latest audit record is version.tags on this artifact.
        let ev = st.events_after(0, 100).unwrap().pop().unwrap();
        assert_eq!(ev.kind, AuditKind::VersionTags.as_str());
        assert_eq!(ev.ids.artifact.as_deref(), Some(a.id.as_str()));
        let body: serde_json::Value = serde_json::from_str(&ev.body).unwrap();
        assert_eq!(body["n"], 1);
        assert_eq!(body["tags"], serde_json::json!(["Approved", "rc1"]));
        assert_eq!(body["added"], serde_json::json!(["rc1"]));
        assert_eq!(body["removed"], serde_json::json!(["Demo", "v1.0"]));

        // Clear via empty Replace.
        let cleared = st
            .edit_version_tags(DAEMON, &aid, 1, None, &VersionTagEdit::Replace(vec![]))
            .unwrap();
        assert!(cleared.changed);
        assert!(cleared.after.is_empty());
        assert_eq!(cleared.removed, ["Approved", "rc1"]);
    }

    #[test]
    fn enforces_cap_validation_and_missing_targets() {
        let (_dir, st) = store();
        let (a, _) = st
            .create_artifact(
                DAEMON,
                validate(publish_req(Some("Cap"), "<h1>v1</h1>", &[])).unwrap(),
                None,
            )
            .unwrap();
        let aid = ArtifactId::parse(&a.id).unwrap();

        let twenty: Vec<String> = (1..=MAX_VERSION_TAGS).map(|i| format!("t{i:02}")).collect();
        st.edit_version_tags(
            DAEMON,
            &aid,
            1,
            None,
            &VersionTagEdit::Replace(twenty.clone()),
        )
        .unwrap();

        // Adding a 21st tag fails with too_many_tags.
        let err = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                None,
                &VersionTagEdit::Change {
                    add: s(&["t21"]),
                    remove: vec![],
                },
            )
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Invalid {
                code: "too_many_tags",
                ..
            }
        ));

        // Swapping one out while adding one stays at 20 and succeeds.
        let swapped = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                None,
                &VersionTagEdit::Change {
                    add: s(&["t21"]),
                    remove: s(&["t01"]),
                },
            )
            .unwrap();
        assert!(swapped.changed);
        assert_eq!(swapped.after.len(), MAX_VERSION_TAGS);

        // Invalid tag text fails with invalid_tag.
        let err = st
            .edit_version_tags(
                DAEMON,
                &aid,
                1,
                None,
                &VersionTagEdit::Change {
                    add: s(&["bad/tag"]),
                    remove: vec![],
                },
            )
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Invalid {
                code: "invalid_tag",
                ..
            }
        ));

        // Missing version and missing artifact both return NotFound.
        assert!(matches!(
            st.edit_version_tags(
                DAEMON,
                &aid,
                99,
                None,
                &VersionTagEdit::Change {
                    add: s(&["x"]),
                    remove: vec![],
                },
            ),
            Err(CoreError::NotFound)
        ));
        let missing = ArtifactId::generate();
        assert!(matches!(
            st.edit_version_tags(
                DAEMON,
                &missing,
                1,
                None,
                &VersionTagEdit::Change {
                    add: s(&["x"]),
                    remove: vec![],
                },
            ),
            Err(CoreError::NotFound)
        ));
    }

    #[test]
    fn restore_fork_and_delete_semantics() {
        let (_dir, st) = store();
        let (a, _) = st
            .create_artifact(
                DAEMON,
                validate(publish_req(Some("Orig"), "<h1>v1</h1>", &["v1.0"])).unwrap(),
                None,
            )
            .unwrap();
        let aid = ArtifactId::parse(&a.id).unwrap();
        let mut p2 = validate(publish_req(None, "<h1>v2</h1>", &["v2.0"])).unwrap();
        p2.if_version = Some(1);
        let (_, v2) = st.publish_version(DAEMON, &aid, p2, None).unwrap();
        assert_eq!(v2.n, 2);
        assert_eq!(v2.tags, ["v2.0"]);

        // Restore v1 into v3: v3 carries no tags, v1 keeps its tag.
        let (_, v3) = st.restore_version(DAEMON, &aid, 1, 2, None).unwrap();
        assert_eq!(v3.n, 3);
        assert!(v3.tags.is_empty());
        assert_eq!(st.get_version(&aid, 1).unwrap().unwrap().tags, ["v1.0"]);

        // Fork v1: new artifact's v1 carries no tags.
        let (forked, fv1) = st.fork_artifact(DAEMON, &aid, Some(1), None, None).unwrap();
        assert!(fv1.tags.is_empty());
        let fid = ArtifactId::parse(&forked.id).unwrap();
        assert!(st.get_version(&fid, 1).unwrap().unwrap().tags.is_empty());

        // Deleting the artifact deletes its version_tags rows in the same tx.
        st.delete_artifact(DAEMON, &aid).unwrap();
        let left: i64 = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM version_tags WHERE artifact_id = ?1",
                    params![a.id],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(left, 0);
    }
}
