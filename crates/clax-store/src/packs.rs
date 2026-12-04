//! The packs each version carries (`pack_versions`, migration 72), and the
//! version check every way of making a version passes through
//! ([`clax_core::packs`]).
//!
//! - **Where it runs.** `record_version_locked` (publish, ClaxBot's
//!   `draft.publish`, create, restore, drafts, live snapshots, a job's
//!   publish step and pushed commits) and a fork ([`Store::fork_artifact`])
//!   ask [`Store::version_packs_to_record`] for the new version's packs
//!   under the artifact's content lock, after the version's files are known
//!   and before anything of it is written; a refusal leaves no content and
//!   no row. The packs it answers are written in the version's own
//!   transaction ([`record_in`]). A thread's move between live pages
//!   (`crate::site`) copies a version's rows without this check, and so
//!   refuses to copy one that lists packs ([`Store::refuse_listed_packs`]).
//! - **What is checked.** Only a version that lists packs
//!   ([`clax_core::packs::listed`]). Whether it does is read from the
//!   `clax.json` the version is sent; when its `clax.json` is carried from
//!   the version below, from that file, read only when the version holds a
//!   path under `packs/` or removes one (a clax that lists a pack holds its
//!   directory, or is refused `missing_pack`; one that removes its last
//!   pack file and keeps the listing is checked, and so refused). So a
//!   version of an artifact with no `packs/` path reads no file for this,
//!   and every version that lists packs is checked, whatever the versions
//!   below it recorded.
//! - **What is recorded.** The check's answer, once it names each listed
//!   pack exactly once with a well-formed hash ([`checked`]); any other
//!   answer refuses the version before anything is written. With it, what
//!   a run needs of each pack ([`VersionCheck::for_runs`]), recorded in
//!   the same transaction ([`record_in`], `crate::pack_runs`).
//! - **With no check installed** ([`Store::set_version_check`]), a version
//!   that lists packs is refused `packs_unavailable`: a store nobody
//!   configured, and the hosted Worker, never record a pack nothing
//!   checked.

use super::Store;
use clax_core::audit::AuditCtx;
use clax_core::content::ContentStore;
use clax_core::manifest::MANIFEST_PATH;
use clax_core::model::FileMeta;
use clax_core::packs::{
    PackForRuns, Payer, TreeRead, VersionCheck, VersionPack, VersionTree, listed, packs_unavailable,
};

/// The packs a version carries and what a run needs of each.
pub(super) type ToRecord = (Vec<VersionPack>, Vec<PackForRuns>);
use clax_core::publish::{DecodedFile, FileChange, ValidatedPublish};
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::params;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Who pays for the test cases of a version made under `ctx` (the Pack API
/// reference, 9.2, "Who pays"): the ClaxBot run `run` (its run and step)
/// when it made it; else the publisher's person the caller named
/// (`person`, `ValidatedPublish::person`), else the person `ctx` acts as
/// ([`crate::roles::actor_person`]: an agent's person, ClaxBot's person);
/// `None` for Clax itself.
pub(super) fn payer(
    ctx: &AuditCtx,
    run: Option<&(String, i64)>,
    person: Option<&str>,
) -> Option<Payer> {
    let person = person
        .map(str::to_string)
        .or_else(|| crate::roles::actor_person(&ctx.actor))?;
    Some(match run {
        Some((run, step)) => Payer::Run {
            person,
            run: run.clone(),
            step: *step,
        },
        None => Payer::Person(person),
    })
}

/// A candidate's acceptance, as its version check is given it: what its
/// checks decided on this build, by pack hash, and who pays as its
/// proposal decided (`crate::candidates::Candidate::payer`).
#[derive(Clone, Debug, Default)]
pub(super) struct Accepting {
    pub(super) checked: BTreeMap<String, clax_core::packs::CasesRun>,
    pub(super) payer: Option<Payer>,
}

/// Whether `path` is under `packs/`.
fn is_pack_path(path: &str) -> bool {
    path.starts_with("packs/")
}

impl Store {
    /// Installs `check`, which every version that lists packs passes before
    /// it is written (see the [module docs](self)). Replaces any earlier
    /// one.
    pub fn set_version_check(&self, check: Arc<dyn VersionCheck>) {
        *self.version_check.write().unwrap() = Some(check);
    }

    /// The packs version `n` of `id` carries, in name order: none for a
    /// version that lists none, or that was recorded before packs were.
    ///
    /// # Errors
    /// The database's.
    pub fn version_packs(&self, id: &ArtifactId, n: u32) -> Result<Vec<VersionPack>> {
        self.with_read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT name, hash, clax_pack, data FROM pack_versions
                 WHERE artifact_id = ?1 AND version_n = ?2 ORDER BY name",
            )?;
            let rows = stmt
                .query_map(params![id.as_str(), n], |r| {
                    Ok(VersionPack {
                        name: r.get(0)?,
                        hash: r.get(1)?,
                        clax_pack: r.get(2)?,
                        data: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
    }

    /// Whether `pack`, at version `n` of `id`, may bind into a new run on
    /// this build: the installed check's
    /// answer ([`VersionCheck::bindable`]); with none, it binds.
    ///
    /// # Errors
    /// The check's.
    pub fn pack_bindable(
        &self,
        id: &ArtifactId,
        n: u32,
        pack: &VersionPack,
    ) -> Result<clax_core::packs::Bindable> {
        match self.version_check() {
            Some(check) => check.bindable(id, n, pack),
            None => Ok(clax_core::packs::Bindable::Binds),
        }
    }

    /// The build the installed check keeps its packs' test results under
    /// ([`VersionCheck::tests_build`]); `None` with no check, or one that
    /// runs no tests.
    #[must_use]
    pub fn pack_tests_build(&self) -> Option<String> {
        self.version_check().and_then(|c| c.tests_build())
    }

    /// The check installed, when one is.
    pub(super) fn version_check(&self) -> Option<Arc<dyn VersionCheck>> {
        self.version_check.read().unwrap().clone()
    }

    /// The packs the `clax.json` of version `n` of `id`, whose files are
    /// `files`, lists: read only when it has one and a path under `packs/`.
    async fn kept_listing(
        &self,
        id: &ArtifactId,
        n: u32,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<Option<Vec<String>>> {
        if !files.contains_key(MANIFEST_PATH) || !files.keys().any(|p| is_pack_path(p)) {
            return Ok(None);
        }
        let bytes = self
            .content
            .read_file(id, n, MANIFEST_PATH)
            .await?
            .ok_or_else(|| clax_core::content::missing(id, n, MANIFEST_PATH))?;
        Ok(listed(&bytes))
    }

    /// The packs version `expected + 1` of `id` carries, made from `p`
    /// over version `expected`'s files `prev`, `carried` of them carried
    /// unchanged: none when it lists none; else the installed check's
    /// answer, given every file of the version (`carried` read from version
    /// `expected`, the rest from `p`), with what each brings into force.
    /// Under `id`'s content lock, before anything of the version is
    /// written.
    ///
    /// # Errors
    /// `packs_unavailable` when it lists packs and no check is installed;
    /// the check's refusal ([`CoreError::PackRefused`]), or `internal` for
    /// an answer [`checked`] refuses; the content store's.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn version_packs_to_record(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        carried: &[&String],
        prev: &BTreeMap<String, FileMeta>,
        kept_only: bool,
        accepting: Option<&Accepting>,
    ) -> Result<ToRecord> {
        let Some((packs, files)) = self.listed_of(id, expected, p, carried, prev).await? else {
            return Ok((Vec::new(), Vec::new()));
        };
        let check = self.version_check().ok_or_else(packs_unavailable)?;
        let reader = Sent {
            content: &*self.content,
            id,
            below: expected,
            p,
        };
        let n = expected + 1;
        let paid_by = match accepting {
            Some(a) => a.payer.clone(),
            None => payer(ctx, p.run.as_ref(), p.person.as_deref()),
        };
        let mut tree = VersionTree::new(id, n, &packs, &files, &reader)
            .kept_only(kept_only)
            .paid_by(paid_by);
        if let Some(a) = accepting {
            tree = tree.checked_by(&a.checked);
        }
        let answered = checked(&packs, check.check(&tree).await?)?;
        let for_runs = check.for_runs(&tree, &answered).await?;
        Ok((answered, for_runs))
    }

    /// The packs version `expected + 1` of `id`, made from `p` as
    /// [`Store::version_packs_to_record`] makes it, must run the cases of
    /// before it is accepted ([`clax_core::packs::VersionCheck::due`]);
    /// none when it lists none or no check is installed (whose refusal
    /// the version's own check then gives). Under `id`'s content lock.
    ///
    /// # Errors
    /// The check's refusal; the content store's.
    pub(super) async fn version_packs_due(
        &self,
        ctx: &AuditCtx,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        carried: &[&String],
        prev: &BTreeMap<String, FileMeta>,
    ) -> Result<clax_core::packs::Due> {
        let Some((packs, files)) = self.listed_of(id, expected, p, carried, prev).await? else {
            return Ok(clax_core::packs::Due::default());
        };
        let Some(check) = self.version_check() else {
            return Ok(clax_core::packs::Due::default());
        };
        let reader = Sent {
            content: &*self.content,
            id,
            below: expected,
            p,
        };
        let tree = VersionTree::new(id, expected + 1, &packs, &files, &reader).paid_by(payer(
            ctx,
            p.run.as_ref(),
            p.person.as_deref(),
        ));
        check.due(&tree).await
    }

    /// The packs version `expected + 1` of `id`, made from `p` over
    /// version `expected`'s files `prev` (`carried` of them carried
    /// unchanged), lists, with every file it holds; `None` when it lists
    /// none.
    async fn listed_of(
        &self,
        id: &ArtifactId,
        expected: u32,
        p: &ValidatedPublish,
        carried: &[&String],
        prev: &BTreeMap<String, FileMeta>,
    ) -> Result<Option<(Vec<String>, BTreeMap<String, FileMeta>)>> {
        // A version that holds a path under `packs/`, or removes one, may
        // list packs: a carried `clax.json` is read for it.
        let any_pack_path = carried.iter().any(|c| is_pack_path(c))
            || p.files.keys().any(|path| is_pack_path(path));
        let packs = match p.files.get(MANIFEST_PATH) {
            Some(FileChange::Put(f)) => listed(&f.bytes),
            Some(FileChange::Remove) => None,
            None if any_pack_path && carried.iter().any(|c| *c == MANIFEST_PATH) => {
                let bytes = self
                    .content
                    .read_file(id, expected, MANIFEST_PATH)
                    .await?
                    .ok_or_else(|| clax_core::content::missing(id, expected, MANIFEST_PATH))?;
                listed(&bytes)
            }
            None => None,
        };
        let Some(packs) = packs else {
            return Ok(None);
        };
        let mut files: BTreeMap<String, FileMeta> = carried
            .iter()
            .map(|path| ((*path).clone(), prev[*path].clone()))
            .collect();
        for (path, change) in &p.files {
            if let FileChange::Put(f) = change {
                files.insert(
                    path.clone(),
                    FileMeta {
                        content_type: f.content_type.clone(),
                        size: f.bytes.len() as u64,
                        sha256: Some(clax_core::audit::sha256_hex(&f.bytes)),
                    },
                );
            }
        }
        Ok(Some((packs, files)))
    }

    /// The packs a fork `to` of version `n` of `from` carries as its version
    /// 1, checked again: none when the source lists none; else the installed
    /// check's answer over the source's files `files`, read from `from`'s
    /// version `n` (the tree names the fork and its version 1).
    ///
    /// # Errors
    /// As [`Store::version_packs_to_record`].
    pub(super) async fn fork_packs_to_record(
        &self,
        ctx: &AuditCtx,
        person: Option<&str>,
        from: &ArtifactId,
        n: u32,
        to: &ArtifactId,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<ToRecord> {
        let Some(packs) = self.kept_listing(from, n, files).await? else {
            return Ok((Vec::new(), Vec::new()));
        };
        let check = self.version_check().ok_or_else(packs_unavailable)?;
        let reader = Kept {
            content: &*self.content,
            id: from,
            n,
        };
        let tree = VersionTree::new(to, 1, &packs, files, &reader)
            .with_source(from)
            .paid_by(payer(ctx, None, person));
        let answered = checked(&packs, check.check(&tree).await?)?;
        let for_runs = check.for_runs(&tree, &answered).await?;
        Ok((answered, for_runs))
    }

    /// Refuses a copy of version `n` of `id`, whose files are `files`, that
    /// lists packs: a copy that records no `pack_versions` rows (a thread's
    /// move between live pages, `crate::site`) may not carry packs nothing
    /// checked for it.
    ///
    /// # Errors
    /// `invalid_argument` when it lists packs; the content store's.
    pub(super) async fn refuse_listed_packs(
        &self,
        id: &ArtifactId,
        n: u32,
        files: &BTreeMap<String, FileMeta>,
    ) -> Result<()> {
        if self.kept_listing(id, n, files).await?.is_some() {
            return Err(CoreError::invalid(
                "invalid_argument",
                format!(
                    "version {n} of {id} lists packs in its clax.json, and a copy of it would carry them unchecked"
                ),
            ));
        }
        Ok(())
    }

    /// `p`, a draft's first version of the app `of`, with the `packs/`
    /// files of `of`'s current version that `p` does not name, when the
    /// `clax.json` `p` writes lists packs: the draft holds the packs it
    /// lists, as the app's next version from `p` would.
    ///
    /// # Errors
    /// The content store's and the database's.
    pub(super) async fn with_apps_packs(
        &self,
        of: &ArtifactId,
        mut p: ValidatedPublish,
    ) -> Result<ValidatedPublish> {
        let lists = matches!(p.files.get(MANIFEST_PATH),
            Some(FileChange::Put(f)) if listed(&f.bytes).is_some());
        if !lists {
            return Ok(p);
        }
        let Some(app) = self.get_artifact(of)? else {
            return Ok(p);
        };
        let Some(current) = self.get_version(of, app.current_version)? else {
            return Ok(p);
        };
        for (path, meta) in &current.files {
            if !is_pack_path(path) || p.files.contains_key(path) {
                continue;
            }
            let bytes = self
                .content
                .read_file(of, current.n, path)
                .await?
                .ok_or_else(|| clax_core::content::missing(of, current.n, path))?;
            p.files.insert(
                path.clone(),
                FileChange::Put(DecodedFile {
                    bytes,
                    content_type: meta.content_type.clone(),
                }),
            );
        }
        Ok(p)
    }
}

/// The check's answer for a version that lists `listed`, in name order,
/// once it names each listed pack exactly once, and nothing else, each with
/// a hash the store keeps ([`VersionPack::hash_ok`]); else `internal`,
/// before anything of the version is written.
fn checked(listed: &[String], mut answered: Vec<VersionPack>) -> Result<Vec<VersionPack>> {
    answered.sort_by(|a, b| a.name.cmp(&b.name));
    let mut want: Vec<&str> = listed.iter().map(String::as_str).collect();
    want.sort_unstable();
    let got: Vec<&str> = answered.iter().map(|p| p.name.as_str()).collect();
    let bad = |why: String| {
        Err(CoreError::invalid(
            "internal",
            format!("the version check answered {why}, so the version is not recorded"),
        ))
    };
    if got != want {
        return bad(format!(
            "the packs {got:?} for a clax.json that lists {want:?}"
        ));
    }
    if let Some(p) = answered.iter().find(|p| !VersionPack::hash_ok(&p.hash)) {
        return bad(format!(
            "the pack {} with the hash {:?}, which is not sha256: and 64 lowercase hex digits",
            p.name, p.hash
        ));
    }
    Ok(answered)
}

/// Records `packs` as version `n` of `id`'s, with what a run needs of
/// each (`for_runs`), in the version's transaction at `now`.
pub(super) fn record_in(
    tx: &rusqlite::Transaction<'_>,
    id: &ArtifactId,
    n: u32,
    (packs, for_runs): &ToRecord,
    now: &str,
) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO pack_versions (artifact_id, version_n, name, hash, clax_pack, data,
            deps_json, operations_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for p in packs {
        let runs = for_runs.iter().find(|f| f.name == p.name);
        let deps = runs.map_or_else(
            || "{}".to_string(),
            |f| serde_json::to_string(&f.deps).expect("serialisable"),
        );
        let ops = runs.map_or_else(
            || "[]".to_string(),
            |f| serde_json::to_string(&f.operations).expect("serialisable"),
        );
        stmt.execute(params![
            id.as_str(),
            n,
            p.name,
            p.hash,
            p.clax_pack,
            p.data,
            deps,
            ops
        ])?;
    }
    super::pack_runs::texts_in(tx, for_runs, packs, now)
}

/// The files of a version about to be written: those `p` puts, and the rest
/// as version `below` of `id` holds them.
struct Sent<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    below: u32,
    p: &'a ValidatedPublish,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for Sent<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match self.p.files.get(path) {
            Some(FileChange::Put(f)) => Ok(Some(f.bytes.clone())),
            Some(FileChange::Remove) => Ok(None),
            None => self.content.read_file(self.id, self.below, path).await,
        }
    }
}

/// The files of version `n` of `id`, as it holds them.
struct Kept<'a> {
    content: &'a dyn ContentStore,
    id: &'a ArtifactId,
    n: u32,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl TreeRead for Kept<'_> {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.content.read_file(self.id, self.n, path).await
    }
}

/// Who published a version: a person (with no agent session: the shell,
/// the command line on a token, a page), a person's agent (through its
/// session, `versions.session_id`), or a ClaxBot run (`versions.bot_run`,
/// which [`published_by_run_in`] writes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PublisherKind {
    Person,
    Agent,
    Claxbot,
}

/// The version that last wrote a set of files, and who published it
/// ([`Store::files_written_by`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct WrittenBy {
    pub version: u32,
    pub kind: PublisherKind,
    /// The ClaxBot run, for [`PublisherKind::Claxbot`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// Records, in `tx` (version `n`'s own transaction), that ClaxBot's run
/// `run` published version `n` of `id`.
///
/// # Errors
/// The database's.
pub(crate) fn published_by_run_in(
    tx: &rusqlite::Connection,
    id: &ArtifactId,
    n: u32,
    run: &str,
) -> Result<()> {
    tx.prepare_cached("UPDATE versions SET bot_run = ?3 WHERE artifact_id = ?1 AND n = ?2")?
        .execute(params![id.as_str(), n, run])?;
    Ok(())
}

impl Store {
    /// For each group of paths in `groups`, the earliest version of `id` at
    /// or below `n` from which every file of the group has had, in every
    /// version up to `n`, the SHA-256 it has at `n` (its files' metadata,
    /// `FileMeta::sha256`), and who published that version: the version
    /// that last wrote the group's files. A file absent from a version
    /// differs from one present. `None` for a group with a path that
    /// version `n` does not hold or holds with no hash (a version written
    /// before content hashes), and for every group when `n` is no version
    /// of `id`.
    ///
    /// The walk reads the versions from `n` downward, one row at a time,
    /// and stops at the first version at which every group has changed;
    /// it is bounded by the clax's own versions, and reads them all only
    /// when some group's files are unchanged since version 1.
    ///
    /// # Errors
    /// `Corrupt` for a version whose `files_json` is malformed; the
    /// database's.
    pub fn files_written_by(
        &self,
        id: &ArtifactId,
        n: u32,
        groups: &[Vec<String>],
    ) -> Result<Vec<Option<WrittenBy>>> {
        self.with_read(|c| {
            let mut found: Vec<Option<WrittenBy>> = vec![None; groups.len()];
            let mut target: Vec<Option<Vec<String>>> = vec![None; groups.len()];
            let mut open = vec![true; groups.len()];
            let mut stmt = c.prepare_cached(
                "SELECT n, session_id, bot_run, files_json FROM versions
                 WHERE artifact_id = ?1 AND n <= ?2 ORDER BY n DESC",
            )?;
            let mut rows = stmt.query(params![id.as_str(), n])?;
            let mut first = true;
            while let Some(r) = rows.next()? {
                let at: u32 = r.get(0)?;
                if first && at != n {
                    break;
                }
                let session: Option<String> = r.get(1)?;
                let run: Option<String> = r.get(2)?;
                let text: String = r.get(3)?;
                let files: BTreeMap<String, FileMeta> =
                    serde_json::from_str(&text).map_err(|_| CoreError::Corrupt {
                        artifact_id: id.as_str().to_string(),
                        column: "files_json",
                        version: Some(at),
                    })?;
                let by = WrittenBy {
                    version: at,
                    kind: match (&run, &session) {
                        (Some(_), _) => PublisherKind::Claxbot,
                        (None, Some(_)) => PublisherKind::Agent,
                        (None, None) => PublisherKind::Person,
                    },
                    run,
                };
                for (g, paths) in groups.iter().enumerate() {
                    if !open[g] {
                        continue;
                    }
                    let hashes: Option<Vec<String>> = paths
                        .iter()
                        .map(|p| files.get(p).and_then(|f| f.sha256.clone()))
                        .collect();
                    if first {
                        target[g].clone_from(&hashes);
                    }
                    if hashes.is_some() && hashes == target[g] {
                        found[g] = Some(by.clone());
                    } else {
                        open[g] = false;
                    }
                }
                first = false;
                if !open.iter().any(|o| *o) {
                    break;
                }
            }
            Ok(found)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
pub(crate) mod fake;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
