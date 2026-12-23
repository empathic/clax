//! Draft artifacts: an
//! agent's work in progress, published and rendered like any artifact but
//! hidden from every listing (`hidden = 1`, migration 43).
//!
//! A draft of an app (`draft_of`) starts with a copy of the app's documents
//! that its maker reads ([`DraftDocs`]: the owner's level, or on a hosted
//! daemon at an app another person made the caller's level there, or
//! none), private per-viewer subtrees left out, so a page
//! that writes while it renders writes into the copy only: documents live
//! in each artifact's own store, so whoever makes the draft copies them
//! there once it is made (`clax_http::app_data_host::copy_app_docs`, up to
//! [`DRAFT_DOCS_MAX`] documents and [`DRAFT_DOCS_MAX_BYTES`]). A draft reads
//! no other app's documents, whatever its app may read
//! ([`Store::may_read`]): a render's reads reach the agent. Deleting
//! a draft removes its rows and files for good; [`Store::sweep_drafts`]
//! deletes the ones older than [`DRAFT_MAX_AGE`].

use super::Store;
use super::artifacts::delete_record;
use super::docs::caps_in;
use clax_core::audit::AuditCtx;
use clax_core::model::{Artifact, Version};
use clax_core::publish::ValidatedPublish;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

/// Most documents a draft's copy takes from its app.
pub const DRAFT_DOCS_MAX: usize = 2000;
/// Most bytes of stored document JSON a draft's copy takes from its app.
pub const DRAFT_DOCS_MAX_BYTES: usize = 8 * 1024 * 1024;
/// How old a draft gets before the daemon's sweep deletes it.
pub const DRAFT_MAX_AGE: Duration = Duration::from_secs(3600);
/// The directory, under the home's root, where a deleted draft's files wait
/// to be removed: [`Store::delete_draft`] moves them there before it
/// deletes the rows, and every delete and sweep empties it.
pub const DRAFT_TRASH: &str = "draft-trash";

/// A draft as `GET /api/drafts` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DraftRow {
    pub id: String,
    /// The app the draft changes; `None` for a new app's draft.
    pub of: Option<String>,
    pub created_at: String,
}

/// A new draft: its artifact and version 1, and what its document copy took
/// (none from [`Store::create_draft`]: its maker copies them, and says so
/// here).
#[derive(Clone, Debug)]
pub struct NewDraft {
    pub artifact: Artifact,
    pub version: Version,
    pub of: Option<String>,
    pub docs_copied: usize,
    /// Whether the copy stopped at [`DRAFT_DOCS_MAX`] or
    /// [`DRAFT_DOCS_MAX_BYTES`] with documents left.
    pub docs_truncated: bool,
}

/// The hidden artifacts' IDs: loaded on open and added to by
/// [`Store::create_draft`]. Event routing asks it, so an event of a draft
/// never reaches a listing's subscribers without a database read. A
/// deleted draft's ID stays for the life of the store, so events retained
/// from before the delete (an event stream's replay) stay hidden too.
#[derive(Default)]
pub(super) struct HiddenIds(std::sync::RwLock<HashSet<String>>);

impl HiddenIds {
    pub(super) fn load(c: &Connection) -> Result<HiddenIds> {
        let mut stmt = c.prepare("SELECT id FROM artifacts WHERE hidden = 1")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        Ok(HiddenIds(std::sync::RwLock::new(ids)))
    }

    pub(super) fn insert(&self, id: &str) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_string());
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(id)
    }
}

/// Whether the artifact `id` is hidden (a draft), read from the row.
pub(crate) fn is_hidden_in(c: &Connection, id: &str) -> Result<bool> {
    Ok(
        c.prepare_cached("SELECT hidden FROM artifacts WHERE id = ?1")?
            .query_row(params![id], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some_and(|h| h != 0),
    )
}

/// Whose reading of an app's documents a draft's copy of them is
/// (`clax_http::app_data_host::copy_app_docs`).
#[derive(Clone, Debug)]
pub enum DraftDocs {
    /// What the owner reads: every document but private per-viewer ones.
    Owner,
    /// What this caller reads by the app's rules (on a hosted daemon, the
    /// owner at an app shared with them or open by its link).
    As(clax_core::db::Caller),
    /// None: the caller reads no document of the app.
    None,
}

impl Store {
    /// Whether `id` is, or was while this store was open, a hidden
    /// artifact (a draft), from memory.
    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.contains(id)
    }

    /// Creates a draft of the app `of` (or of a new app, `None`) from `p`:
    /// a hidden artifact whose version 1 holds `p`'s files, with no
    /// documents yet (its maker copies `of`'s into its own store, see the
    /// module documentation). It has no owner session. Recorded under `ctx`
    /// as any artifact's first version is.
    ///
    /// # Errors
    /// `NotFound` when `of` is missing or deleted; `invalid_args` when `of`
    /// is itself a draft or `p` addresses threads; a publish's errors.
    pub fn create_draft(
        &self,
        ctx: &AuditCtx,
        of: Option<&ArtifactId>,
        p: ValidatedPublish,
    ) -> Result<NewDraft> {
        self.create_draft_with(ctx, of, p, true)
    }

    /// [`Store::create_draft`], with `inherit_net` saying whether the
    /// draft's fetches use `of`'s network grants
    /// ([`Store::net_access`]); false keeps it offline (a bundle update's
    /// check draft).
    ///
    /// # Errors
    /// As [`Store::create_draft`].
    pub fn create_draft_with(
        &self,
        ctx: &AuditCtx,
        of: Option<&ArtifactId>,
        p: ValidatedPublish,
        inherit_net: bool,
    ) -> Result<NewDraft> {
        if !p.addresses.is_empty() {
            return Err(CoreError::invalid(
                "invalid_args",
                "a draft has no threads to address",
            ));
        }
        if let Some(of) = of {
            self.with_read(|c| {
                caps_in(c, of)?;
                if is_hidden_in(c, of.as_str())? {
                    return Err(CoreError::invalid(
                        "invalid_args",
                        "a draft is made of an app, not of another draft",
                    ));
                }
                Ok(())
            })?;
        }
        // A draft whose `clax.json` lists packs holds them as the app's
        // next version would: the app's `packs/` files it does not name
        // are carried into it, so its version passes the version check
        // (`crate::packs`).
        let p = match of {
            Some(of) => self.block_on(self.with_apps_packs(of, p))?,
            None => p,
        };
        let id = ArtifactId::generate();
        let now = self.now();
        let title = p
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled".to_string());
        let caps = p.capabilities.clone().unwrap_or(serde_json::json!({}));
        // A draft's version 1 names its own root, as any artifact's does:
        // of an app or not, it inherits none.
        let contract = super::artifacts::stored_contract(p.contract);
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO artifacts (id, title, description, icon, created_at, updated_at, current_version,
                    pinned, capabilities_json, contract_version, owner_session_id, draft_of, hidden,
                    draft_inherit_net)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0, 0, ?6, ?7, NULL, ?8, 1, ?9)",
                params![
                    id.as_str(),
                    title,
                    p.description,
                    p.icon,
                    now,
                    caps.to_string(),
                    contract,
                    of.map(ArtifactId::as_str),
                    inherit_net
                ],
            )?;
            Ok(())
        })?;
        self.hidden.insert(id.as_str());
        let written = self.block_on(self.write_version_then_async(
            ctx,
            &id,
            0,
            &p,
            &BTreeMap::new(),
            None,
            |_, _| Ok((0, false)),
        ));
        match written {
            Ok((artifact, version, (docs_copied, docs_truncated))) => Ok(NewDraft {
                artifact,
                version,
                of: of.map(|o| o.as_str().to_string()),
                docs_copied,
                docs_truncated,
            }),
            Err(e) => {
                // Version 1 never landed: the zero-version row goes too.
                if let Err(cleanup) = self.with_tx(|tx| {
                    self.artifact_going_tx(tx, id.as_str())?;
                    tx.execute(
                        "DELETE FROM artifacts WHERE id = ?1 AND current_version = 0",
                        params![id.as_str()],
                    )?;
                    Ok(())
                }) {
                    tracing::warn!(draft = id.as_str(), error = %cleanup, "could not remove a failed draft's row");
                }
                Err(e)
            }
        }
    }

    /// Every draft, oldest first.
    pub fn list_drafts(&self) -> Result<Vec<DraftRow>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, draft_of, created_at FROM artifacts WHERE hidden = 1
                 ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(DraftRow {
                    id: r.get(0)?,
                    of: r.get(1)?,
                    created_at: r.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Deletes the draft `id` for good: its row, versions, assets,
    /// documents and leases, and its directory. Recorded as
    /// `artifact.delete` under `ctx`. `false` when `id` is no draft (an
    /// ordinary artifact is left alone).
    ///
    /// The directory moves to [`DRAFT_TRASH`] first, so a delete that fails
    /// keeps its files with its rows (they move back), and files that
    /// cannot be removed after the rows are gone wait there for the next
    /// delete or sweep ([`Store::empty_draft_trash`]).
    ///
    /// # Errors
    /// Database errors, and I/O errors moving the directory.
    pub fn delete_draft(&self, ctx: &AuditCtx, id: &ArtifactId) -> Result<bool> {
        if !self.with_read(|c| is_hidden_in(c, id.as_str()))? {
            return Ok(false);
        }
        let dir = self.home.artifact_dir(id);
        let trash = self.home.root().join(DRAFT_TRASH);
        std::fs::create_dir_all(&trash)?;
        let held = trash.join(format!("{}-{}", id.as_str(), clax_core::new_ulid()));
        let moved = match std::fs::rename(&dir, &held) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        let gone = self.with_tx(|tx| {
            let Some((title, current)) = tx
                .query_row(
                    "SELECT title, current_version FROM artifacts WHERE id = ?1 AND hidden = 1",
                    params![id.as_str()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)),
                )
                .optional()?
            else {
                return Ok(false);
            };
            self.artifact_going_tx(tx, id.as_str())?;
            for sql in [
                "DELETE FROM docs WHERE artifact_id = ?1",
                "DELETE FROM leases WHERE artifact_id = ?1",
                "DELETE FROM assets WHERE artifact_id = ?1",
                "DELETE FROM watches WHERE artifact_id = ?1",
                "DELETE FROM viewer_seen WHERE artifact_id = ?1",
                "DELETE FROM version_threads WHERE artifact_id = ?1",
                "DELETE FROM versions WHERE artifact_id = ?1",
                "DELETE FROM db_read_grants WHERE reader_id = ?1 OR source_id = ?1",
                "DELETE FROM artifacts WHERE id = ?1",
            ] {
                tx.execute(sql, params![id.as_str()])?;
            }
            if current > 0 {
                self.record_audit(
                    tx,
                    ctx,
                    delete_record(&self.now(), id.as_str(), &title, current),
                )?;
            }
            Ok(true)
        });
        if !matches!(gone, Ok(true)) && moved {
            // The rows stay (or were never a draft's): so do the files.
            if let Err(e) = std::fs::rename(&held, &dir) {
                tracing::warn!(draft = id.as_str(), error = %e, "could not move a draft's files back");
            }
        }
        if gone? {
            self.empty_draft_trash();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Removes what [`DRAFT_TRASH`] holds; what cannot be removed is logged
    /// and stays for the next call.
    pub fn empty_draft_trash(&self) {
        let trash = self.home.root().join(DRAFT_TRASH);
        let entries = match super::assets::read_dir_or_empty(&trash) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the draft trash");
                return;
            }
        };
        for entry in entries {
            let removed = if entry.is_dir() {
                std::fs::remove_dir_all(&entry)
            } else {
                std::fs::remove_file(&entry)
            };
            if let Err(e) = removed {
                tracing::warn!(path = %entry.display(), error = %e, "could not remove a deleted draft's files");
            }
        }
    }

    /// Deletes ([`Store::delete_draft`]) every draft created before `now -
    /// max_age`, going on past one that fails (logged, retried next sweep),
    /// then empties [`DRAFT_TRASH`]; the IDs it deleted.
    ///
    /// # Errors
    /// Listing the drafts.
    pub fn sweep_drafts(
        &self,
        ctx: &AuditCtx,
        now: chrono::DateTime<chrono::Utc>,
        max_age: Duration,
    ) -> Result<Vec<String>> {
        let age = chrono::Duration::from_std(max_age).unwrap_or(chrono::Duration::MAX);
        let cutoff = now
            .checked_sub_signed(age)
            .unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let old: Vec<String> = self
            .list_drafts()?
            .into_iter()
            .filter(|d| d.created_at < cutoff)
            .map(|d| d.id)
            .collect();
        let mut gone = Vec::with_capacity(old.len());
        for id in old {
            match ArtifactId::parse(&id).and_then(|aid| self.delete_draft(ctx, &aid)) {
                Ok(true) => gone.push(id),
                Ok(false) => {}
                Err(e) => tracing::warn!(draft = id, error = %e, "could not delete an old draft"),
            }
        }
        self.empty_draft_trash();
        Ok(gone)
    }

    /// Records a render of draft `id`'s files whose digest is `digest`
    /// ([`clax_core::digest::files_digest`]), clean or not; a later render
    /// of the same digest replaces it. `NotFound` when `id` is no draft.
    ///
    /// # Errors
    /// `NotFound`; database errors.
    pub fn record_render(&self, id: &ArtifactId, digest: &str, clean: bool) -> Result<()> {
        let now = self.now();
        self.with_tx(|tx| {
            let n = tx.execute(
                "INSERT INTO draft_renders (draft_id, digest, clean, created_at)
                 SELECT id, ?2, ?3, ?4 FROM artifacts WHERE id = ?1 AND hidden = 1
                 ON CONFLICT (draft_id, digest) DO UPDATE SET clean = ?3, created_at = ?4",
                params![id.as_str(), digest, clean, now],
            )?;
            if n == 0 {
                return Err(CoreError::NotFound);
            }
            Ok(())
        })
    }

    /// Whether draft `id` has a clean render of the files whose digest is
    /// `digest` ([`Store::record_render`]).
    ///
    /// # Errors
    /// Database errors.
    pub fn clean_render(&self, id: &str, digest: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM draft_renders
                     WHERE draft_id = ?1 AND digest = ?2 AND clean = 1)",
                params![id, digest],
                |r| r.get(0),
            )?)
        })
    }

    /// The digest ([`clax_core::digest::manifest_digest`]) of the files
    /// the next version of `named` (`None`: a new app) holds when `p` is
    /// published on version `base`: its own files and those of `base` it
    /// carries. The render gate compares it with the draft's.
    ///
    /// # Errors
    /// The store's and the content store's.
    pub(crate) async fn next_files_digest(
        &self,
        named: Option<&ArtifactId>,
        base: u32,
        p: &ValidatedPublish,
    ) -> Result<Option<String>> {
        let prev = match named {
            Some(id) if base > 0 => self
                .get_version(id, base)?
                .map(|v| v.files)
                .unwrap_or_default(),
            _ => BTreeMap::new(),
        };
        let mut files = BTreeMap::new();
        for path in super::artifacts::carried_of(&prev, p, false) {
            let mut meta = prev[path].clone();
            if meta.sha256.is_none()
                && let Some(id) = named
                && let Some(bytes) = self.content.read_file(id, base, path).await?
            {
                meta.sha256 = Some(clax_core::audit::sha256_hex(&bytes));
            }
            files.insert(path.clone(), meta);
        }
        for (path, change) in &p.files {
            if let clax_core::publish::FileChange::Put(f) = change {
                files.insert(
                    path.clone(),
                    clax_core::model::FileMeta {
                        content_type: f.content_type.clone(),
                        size: f.bytes.len() as u64,
                        sha256: Some(clax_core::audit::sha256_hex(&f.bytes)),
                    },
                );
            }
        }
        Ok(clax_core::digest::manifest_digest(&files))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::app_data::shim::Docs;
    use crate::docs::Pin;
    use crate::test_util::{DAEMON, artifact_with_caps, session, store};
    use clax_core::db::{Caller, Level};
    use clax_core::publish::validate;
    use serde_json::{Value, json};

    const OWNER: Caller = Caller {
        level: Level::Owner,
        viewer: None,
        person: clax_core::visibility::Author::Owner,
        via_page: false,
    };

    /// A draft's version 1 titled `title`, declaring `caps` and the root
    /// contract `clax@1.0`.
    fn publish(title: &str, caps: Option<Value>) -> ValidatedPublish {
        let mut req = json!({
            "title": title,
            "contract": "clax@1.0",
            "files": {"index.html": {"content": "<main>draft</main>", "encoding": "utf8"}}
        });
        if let Some(c) = caps {
            req["capabilities"] = c;
        }
        validate(serde_json::from_value(req).unwrap()).unwrap()
    }

    fn count(st: &Store, sql: &str, id: &str) -> i64 {
        st.with_read(|c| Ok(c.query_row(sql, params![id], |r| r.get(0))?))
            .unwrap()
    }

    fn set(st: &Store, id: &ArtifactId, path: &str, data: Value, caller: &Caller) {
        let lww = Pin {
            if_version: None,
            lww: true,
        };
        Docs::of(st)
            .doc_set(DAEMON, id, path, data, lww, caller)
            .unwrap();
    }

    #[test]
    fn a_draft_holds_no_documents_of_its_own_and_stays_unlisted() {
        // On the pool and the home's files: it reopens the home.
        let (_d, st) = crate::test_util::pool_store();
        let app = artifact_with_caps(&st, json!({"db": {}}));
        set(&st, &app, "notes/n1", json!({"t": 1}), &OWNER);

        let d = st
            .create_draft(
                DAEMON,
                Some(&app),
                publish("Draft", Some(json!({"db": {}}))),
            )
            .unwrap();
        // Its maker copies the app's documents into its own store.
        assert_eq!((d.docs_copied, d.docs_truncated), (0, false));
        assert_eq!(d.of.as_deref(), Some(app.as_str()));
        assert_eq!(d.version.n, 1);
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        assert!(
            Docs::of(&st)
                .doc_get(&did, "notes/n1", &OWNER)
                .unwrap()
                .is_none()
        );
        assert!(st.is_hidden(did.as_str()) && !st.is_hidden(app.as_str()));
        assert!(st.get_artifact(&did).unwrap().is_some(), "a draft renders");
        let listed: Vec<String> = st
            .list_artifacts()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(listed, vec![app.to_string()]);
        assert_eq!(
            st.list_drafts().unwrap(),
            vec![DraftRow {
                id: d.artifact.id.clone(),
                of: Some(app.to_string()),
                created_at: d.artifact.created_at.clone(),
            }]
        );
        let reopened = Store::open(st.home()).unwrap();
        assert!(
            reopened.is_hidden(did.as_str()),
            "the hidden set survives a restart"
        );
    }

    #[test]
    fn a_draft_names_its_own_root_contract_and_inherits_none() {
        let (_d, st) = store();
        let (app, _) = st
            .create_artifact(DAEMON, publish("App", None), None)
            .unwrap();
        let app = ArtifactId::parse(&app.id).unwrap();
        for of in [Some(&app), None] {
            let mut undeclared = publish("Draft", None);
            undeclared.contract = None;
            // Declaring none, it is given the one its page calls for,
            // whatever the app it is of declares.
            let d = st.create_draft(DAEMON, of, undeclared).unwrap();
            assert_eq!(d.artifact.contract_version, "clax@1.0");
            let d = st.create_draft(DAEMON, of, publish("Draft", None)).unwrap();
            assert_eq!(d.artifact.contract_version, "clax@1.0");
        }
    }

    #[test]
    fn a_new_apps_draft_copies_nothing_and_drafts_of_drafts_are_refused() {
        let (_d, st) = store();
        let d = st.create_draft(DAEMON, None, publish("New", None)).unwrap();
        assert_eq!((d.docs_copied, d.docs_truncated, d.of), (0, false, None));
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        assert!(matches!(
            st.create_draft(DAEMON, Some(&did), publish("x", None)),
            Err(CoreError::Invalid {
                code: "invalid_args",
                ..
            })
        ));
        let ghost = ArtifactId::parse("zzzzzzzzzzzz").unwrap();
        assert!(matches!(
            st.create_draft(DAEMON, Some(&ghost), publish("x", None)),
            Err(CoreError::NotFound)
        ));
        assert_eq!(
            st.list_drafts().unwrap().len(),
            1,
            "a refused draft leaves no row"
        );
    }

    #[test]
    fn delete_removes_every_row_and_the_files_and_spares_apps() {
        // On the pool and the home's files: it reads the draft's directory.
        let (_d, st) = crate::test_util::pool_store();
        let app = artifact_with_caps(&st, json!({"db": {}}));
        set(&st, &app, "notes/n1", json!({}), &OWNER);
        let d = st
            .create_draft(
                DAEMON,
                Some(&app),
                publish("Draft", Some(json!({"db": {}}))),
            )
            .unwrap();
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        let dir = st.home().artifact_dir(&did);
        assert!(dir.exists());
        assert!(
            !st.delete_draft(DAEMON, &app).unwrap(),
            "an app is no draft"
        );
        assert!(st.get_artifact(&app).unwrap().is_some());
        assert!(st.delete_draft(DAEMON, &did).unwrap());
        assert!(!st.delete_draft(DAEMON, &did).unwrap());
        for sql in [
            "SELECT COUNT(*) FROM artifacts WHERE id = ?1",
            "SELECT COUNT(*) FROM versions WHERE artifact_id = ?1",
        ] {
            assert_eq!(count(&st, sql, did.as_str()), 0, "{sql}");
        }
        assert!(
            Docs::of(&st)
                .doc_get(&app, "notes/n1", &OWNER)
                .unwrap()
                .is_some()
        );
        assert!(!dir.exists());
        assert!(
            st.is_hidden(did.as_str()),
            "its retained events stay hidden"
        );
    }

    #[test]
    fn sweep_deletes_drafts_older_than_the_age_and_keeps_newer_ones() {
        let (_d, st) = store();
        let old = st.create_draft(DAEMON, None, publish("Old", None)).unwrap();
        let new = st.create_draft(DAEMON, None, publish("New", None)).unwrap();
        st.with_tx(|tx| {
            tx.execute(
                "UPDATE artifacts SET created_at = '2026-10-12T10:00:00.000Z' WHERE id = ?1",
                params![old.artifact.id],
            )?;
            tx.execute(
                "UPDATE artifacts SET created_at = '2026-10-12T10:30:00.000Z' WHERE id = ?1",
                params![new.artifact.id],
            )?;
            Ok(())
        })
        .unwrap();
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc();
        assert!(
            st.sweep_drafts(DAEMON, at("2026-10-12T11:00:00Z"), DRAFT_MAX_AGE)
                .unwrap()
                .is_empty(),
            "an hour old exactly is kept"
        );
        assert_eq!(
            st.sweep_drafts(DAEMON, at("2026-10-12T11:01:00Z"), DRAFT_MAX_AGE)
                .unwrap(),
            vec![old.artifact.id.clone()]
        );
        let left: Vec<String> = st
            .list_drafts()
            .unwrap()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(left, vec![new.artifact.id]);
    }

    #[test]
    fn the_sweep_goes_on_past_a_draft_it_cannot_delete() {
        // On the pool and the home's files: it reads the draft's directory.
        let (_d, st) = crate::test_util::pool_store();
        let stuck = st
            .create_draft(DAEMON, None, publish("Stuck", None))
            .unwrap();
        let old = st.create_draft(DAEMON, None, publish("Old", None)).unwrap();
        st.with_tx(|tx| {
            tx.execute(
                "UPDATE artifacts SET created_at = '2026-10-12T09:00:00.000Z' WHERE id IN (?1, ?2)",
                params![stuck.artifact.id, old.artifact.id],
            )?;
            // A row whose foreign key holds the draft's row.
            tx.execute(
                "INSERT INTO threads (id, artifact_id, version_n, anchor_json, created_at)
                 VALUES ('t_stuck', ?1, 1, '{}', 'x')",
                params![stuck.artifact.id],
            )?;
            Ok(())
        })
        .unwrap();
        let sid = ArtifactId::parse(&stuck.artifact.id).unwrap();
        assert!(st.delete_draft(DAEMON, &sid).is_err());
        assert!(
            st.home().artifact_dir(&sid).exists(),
            "a delete that fails keeps the files with the row"
        );
        let at = chrono::DateTime::parse_from_rfc3339("2026-10-12T11:00:00Z")
            .unwrap()
            .to_utc();
        assert_eq!(
            st.sweep_drafts(DAEMON, at, DRAFT_MAX_AGE).unwrap(),
            vec![old.artifact.id.clone()]
        );
        let left: Vec<String> = st
            .list_drafts()
            .unwrap()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(left, vec![stuck.artifact.id]);
    }

    #[test]
    fn files_a_delete_could_not_remove_go_on_the_next_sweep() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, st) = store();
        let d = st
            .create_draft(DAEMON, None, publish("Draft", None))
            .unwrap();
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        let locked = st.home().artifact_dir(&did).join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("f"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(st.delete_draft(DAEMON, &did).unwrap());
        assert!(
            !st.home().artifact_dir(&did).exists(),
            "the files leave at once"
        );
        let trash = st.home().root().join(DRAFT_TRASH);
        let held: Vec<_> = std::fs::read_dir(&trash).unwrap().collect();
        assert_eq!(
            held.len(),
            1,
            "what could not be removed waits in the trash"
        );
        for e in walk(&trash) {
            std::fs::set_permissions(&e, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let at = st.now_utc();
        assert!(
            st.sweep_drafts(DAEMON, at, DRAFT_MAX_AGE)
                .unwrap()
                .is_empty()
        );
        assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 0);
    }

    /// A draft whose own store took a copy owes its erase when its row
    /// goes for good, deleted or swept, though no `ArtifactDeleted` is
    /// published for it; one whose store took none owes nothing. Forgotten,
    /// none of its keys is left.
    #[test]
    fn a_draft_whose_store_took_a_copy_owes_its_erase_when_deleted_or_swept() {
        let (_d, st) = store();
        let draft = |title: &str| {
            let d = st.create_draft(DAEMON, None, publish(title, None)).unwrap();
            ArtifactId::parse(&d.artifact.id).unwrap()
        };
        let deleted = draft("Deleted");
        let swept = draft("Swept");
        let never = draft("Never copied");
        st.clax_object_made(&deleted).unwrap();
        st.clax_sessions_hand(&swept).unwrap();
        assert!(st.delete_draft(DAEMON, &deleted).unwrap());
        assert!(st.delete_draft(DAEMON, &never).unwrap());
        assert_eq!(st.clax_erases_owed(10).unwrap(), [deleted.as_str()]);
        st.with_tx(|tx| {
            tx.execute(
                "UPDATE artifacts SET created_at = '2026-10-12T09:00:00.000Z' WHERE id = ?1",
                params![swept.as_str()],
            )?;
            Ok(())
        })
        .unwrap();
        let at = chrono::DateTime::parse_from_rfc3339("2026-10-12T11:00:00Z")
            .unwrap()
            .to_utc();
        assert_eq!(
            st.sweep_drafts(DAEMON, at, DRAFT_MAX_AGE).unwrap(),
            [swept.as_str()]
        );
        let mut want = vec![deleted.as_str().to_string(), swept.as_str().to_string()];
        want.sort();
        assert_eq!(st.clax_erases_owed(10).unwrap(), want, "its row is gone");
        for a in &want {
            st.clax_forget(a).unwrap();
        }
        assert!(st.clax_erases_owed(10).unwrap().is_empty());
        for a in [&deleted, &swept] {
            assert_eq!(
                count(
                    &st,
                    "SELECT COUNT(*) FROM install WHERE k LIKE '%:' || ?1",
                    a.as_str()
                ),
                0,
                "no key of {a:?} is kept"
            );
        }
    }

    /// Every directory under `dir`, `dir` included.
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = vec![dir.to_path_buf()];
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(walk(&p));
            }
        }
        out
    }

    #[test]
    fn a_draft_reads_no_other_app_whatever_its_apps_grants_and_shares() {
        use crate::grants::ReadAccess;
        let (_d, st) = store();
        let b = artifact_with_caps(&st, json!({"db": {}}));
        let a = artifact_with_caps(&st, json!({"db": {"read": [b.as_str()]}}));
        st.grant_read(DAEMON, &a, &b).unwrap();
        assert_eq!(st.may_read(&a, &b).unwrap(), ReadAccess::Granted);
        let caps = json!({"db": {"read": [b.as_str()]}});
        let d = st
            .create_draft(DAEMON, Some(&a), publish("Draft", Some(caps.clone())))
            .unwrap();
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        assert_eq!(
            st.may_read(&did, &b).unwrap(),
            ReadAccess::NotGranted,
            "the app's grant is not the owner's consent to the agent"
        );
        // A share the source declares to the draft does not count either.
        let shared = artifact_with_caps(&st, json!({"db": {"share": {"read": [did.as_str()]}}}));
        assert_eq!(st.may_read(&did, &shared).unwrap(), ReadAccess::NotGranted);
        let fresh = st
            .create_draft(DAEMON, None, publish("New", Some(caps)))
            .unwrap();
        let fresh = ArtifactId::parse(&fresh.artifact.id).unwrap();
        st.grant_read(DAEMON, &fresh, &b).unwrap();
        assert_eq!(
            st.may_read(&fresh, &b).unwrap(),
            ReadAccess::NotGranted,
            "a new app's draft reads nothing either, even granted"
        );
    }

    #[test]
    fn a_draft_makes_no_inbox_item_and_takes_no_watch() {
        let (_d, st) = store();
        let sid = session(&st, "claude", "h1");
        let d = st.create_draft(DAEMON, None, publish("New", None)).unwrap();
        let did = ArtifactId::parse(&d.artifact.id).unwrap();
        // What a session's first version of an artifact makes, refused here.
        let made = st
            .with_tx(|tx| {
                super::super::inbox::note_version(tx, did.as_str(), 1, Some(&sid), None, &st.now())
            })
            .unwrap();
        assert!(made.is_empty());
        assert_eq!(
            count(
                &st,
                "SELECT COUNT(*) FROM inbox_items WHERE artifact_id = ?1",
                did.as_str()
            ),
            0
        );
        for r in [
            st.watch(DAEMON, &sid, &did, true).map(drop),
            st.ensure_watch(DAEMON, &sid, &did).map(drop),
        ] {
            assert!(
                matches!(r, Err(CoreError::Invalid { code: "draft", .. })),
                "{r:?}"
            );
        }
    }
}
