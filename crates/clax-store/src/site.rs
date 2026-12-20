//! Site-wide threads of live pages (spec 2026-10-05-chrome-overlay-design
//! §7.1): every live page of an origin with its threads, the merge rules
//! that map paths to one canonical page, and moving threads between pages.

use super::Store;
use super::live::{LivePage, PAGES_OF_ORIGIN, materialize};
use super::threads::threads_of_many;
use super::watches::{Cause, Wrote};
use clax_core::anchor::Anchor;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord, content_manifest_sha256, sha256_hex};
use clax_core::live::{PageKey, PathPattern, winning_rule};
use clax_core::model::{FileMeta, Thread, Version};
use clax_core::{ArtifactId, CoreError, Result, new_ulid};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Merge rules one origin may hold.
pub const MAX_RULES: usize = 64;
/// Threads one rule application (or un-merge) re-files; the caller repeats
/// the request for the rest.
pub const MAX_REFILE: usize = 200;
/// How many times [`Store::refile_threads`] plans again when a thread
/// changes under it.
const REFILE_ATTEMPTS: u32 = 4;
/// The note of a version a move copied to its new page.
pub const MOVED_NOTE: &str = "moved";
/// A thread's move by the owner.
pub const KIND_MOVE: &str = "move";
/// A thread's move by a merge rule.
pub const KIND_MERGE: &str = "merge";
/// A thread's move back to its own path's page when its rule was deleted.
pub const KIND_UNMERGE: &str = "unmerge";
/// A thread's move from a joined origin's page onto its site's page of the
/// same path (spec §7.2).
pub const KIND_JOIN: &str = "join";

/// A merge rule: the live pages of `origin` whose path `pattern` matches
/// are one page, the canonical page whose path is `pattern`. `deleting`
/// while a deleted rule's threads are still being moved back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LiveRule {
    pub id: String,
    pub origin: String,
    pub pattern: String,
    pub created_at: String,
    pub deleting: bool,
}

/// The rules of the site of origin `?1` in force (its key's: spec §7.2),
/// oldest first.
pub(crate) const RULES_OF_ORIGIN: &str =
    "SELECT id, origin, pattern, created_at, deleted_at IS NOT NULL FROM live_rules
    WHERE origin = COALESCE((SELECT site FROM live_sites WHERE origin = ?1), ?1)
        AND deleted_at IS NULL ORDER BY created_at, id";
const RULE_COLUMNS: &str =
    "SELECT id, origin, pattern, created_at, deleted_at IS NOT NULL FROM live_rules";
/// The live pages of the site of origin `?1` with their title and current
/// version.
pub(crate) const SITE_PAGES: &str =
    "SELECT p.artifact_id, p.origin, p.path, a.title, a.current_version
    FROM live_pages p JOIN artifacts a ON a.id = p.artifact_id
    WHERE p.origin = COALESCE((SELECT site FROM live_sites WHERE origin = ?1), ?1)
        AND a.deleted_at IS NULL";
/// The pending pages of the site of origin `?1` (its other origins' pages a
/// join has not settled yet), as [`SITE_PAGES`].
pub(crate) const PENDING_SITE_PAGES: &str =
    "SELECT p.artifact_id, p.origin, p.path, a.title, a.current_version
    FROM live_sites s JOIN live_pages p ON p.origin = s.origin
    JOIN artifacts a ON a.id = p.artifact_id
    WHERE s.site = COALESCE((SELECT site FROM live_sites WHERE origin = ?1), ?1)
        AND p.origin <> s.site AND a.deleted_at IS NULL";
/// The threads of the pages of `?1` (a JSON array of artifact IDs), without
/// comments: ID, page, `live_path` and anchor (and creation time), those
/// the instance holds and those it keeps a summary of
/// (`crate::thread_rows`).
pub(crate) const REFILE_CANDIDATES: &str =
    "SELECT t.id, t.artifact_id, t.live_path, t.anchor_json, t.created_at
    FROM threads t JOIN artifacts a ON a.id = t.artifact_id
    WHERE a.deleted_at IS NULL AND t.artifact_id IN (SELECT value FROM json_each(?1))
    UNION ALL
    SELECT t.thread_id, t.artifact_id, t.live_path, t.anchor_json, t.created_at
    FROM thread_summaries t JOIN artifacts a ON a.id = t.artifact_id
    WHERE a.deleted_at IS NULL AND t.artifact_id IN (SELECT value FROM json_each(?1))
    ORDER BY 5, 1";
/// The threads of the canonical page `?1` made at another path than the
/// pattern's own (merged there, made at a path a rule mapped, or moved to
/// such a URL): ID, page, `live_path` and anchor (and creation time), held
/// or summarised. A thread made at, or moved onto, the pattern's own path
/// has no `live_path` and stays.
pub(crate) const TO_UNMERGE: &str = "SELECT id, artifact_id, live_path, anchor_json, created_at
    FROM threads WHERE artifact_id = ?1 AND live_path IS NOT NULL
    UNION ALL
    SELECT thread_id, artifact_id, live_path, anchor_json, created_at
    FROM thread_summaries WHERE artifact_id = ?1 AND live_path IS NOT NULL
    ORDER BY 5, 1";
/// Of the threads of `?1` (a JSON array), those on a live page of origin
/// `?2` made at path `?3` (their `live_path`, else their page's path),
/// held or summarised.
pub(crate) const PENDING_AT_PATH: &str = "SELECT t.id FROM json_each(?1) j
    CROSS JOIN threads t ON t.id = j.value
    JOIN live_pages p ON p.artifact_id = t.artifact_id
    WHERE p.origin = ?2 AND COALESCE(t.live_path, p.path) = ?3
    UNION ALL
    SELECT t.thread_id FROM json_each(?1) j
    CROSS JOIN thread_summaries t ON t.thread_id = j.value
    JOIN live_pages p ON p.artifact_id = t.artifact_id
    WHERE p.origin = ?2 AND COALESCE(t.live_path, p.path) = ?3";
/// The version links of thread `?1`: its own rows', or, for a thread
/// another store holds, its summary's (with no source).
pub(crate) const LINKS_OF_THREAD: &str =
    "SELECT artifact_id, version_n, source, created_at FROM version_threads WHERE thread_id = ?1
    UNION ALL
    SELECT s.artifact_id, v.version_n, '', v.created_at FROM thread_summary_versions v
    JOIN thread_summaries s ON s.thread_id = v.thread_id WHERE v.thread_id = ?1";
/// A moved thread's pending address follows it to page `?2`.
pub(crate) const PENDING_TO: &str = "UPDATE live_pending SET artifact_id = ?2 WHERE thread_id = ?1";
/// A moved thread's pick follows it to page `?2`...
pub(crate) const PICKS_TO: &str =
    "UPDATE OR IGNORE live_picks SET artifact_id = ?2 WHERE thread_id = ?1";
/// ...and a pick that could not (page `?2` has its pick ID) is dropped.
pub(crate) const PICKS_LEFT: &str =
    "DELETE FROM live_picks WHERE thread_id = ?1 AND artifact_id <> ?2";
/// The live sessions watching page `?1` watch page `?2` too, as they did;
/// returns each watch it made.
pub(crate) const WATCHES_TO: &str =
    "INSERT OR IGNORE INTO watches (session_id, artifact_id, replies_armed, created_at, source)
    SELECT w.session_id, ?2, w.replies_armed, ?3, w.source FROM watches w
    CROSS JOIN sessions s ON s.id = w.session_id
    WHERE w.artifact_id = ?1 AND s.ended_at IS NULL
    RETURNING session_id, replies_armed, source";
/// The live sessions thread `?1` was sent to, or has feedback not yet
/// acknowledged for, watch page `?2`; returns each watch it made.
pub(crate) const TARGETS_TO: &str =
    "INSERT OR IGNORE INTO watches (session_id, artifact_id, replies_armed, created_at, source)
    SELECT x.sid, ?2, 1, ?3, 'direct' FROM
        (SELECT target_session_id AS sid FROM threads WHERE id = ?1
         UNION SELECT target_session_id FROM thread_summaries WHERE thread_id = ?1
         UNION SELECT target_session_id FROM feedback
            WHERE thread_id = ?1 AND acknowledged_at IS NULL) x
    CROSS JOIN sessions s ON s.id = x.sid
    WHERE x.sid IS NOT NULL AND s.ended_at IS NULL
    RETURNING session_id, replies_armed, source";

/// Runs [`WATCHES_TO`] or [`TARGETS_TO`] (`sql`) for thread or page `from`
/// and page `to`; returns each watch it made, as `(session, arming,
/// source)`.
fn carry_watches(
    tx: &rusqlite::Transaction<'_>,
    sql: &str,
    from: &str,
    to: &str,
    now: &str,
) -> Result<Vec<(String, bool, String)>> {
    let mut q = tx.prepare_cached(sql)?;
    let made = q
        .query_map(params![from, to, now], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(made)
}

fn row_to_rule(r: &rusqlite::Row<'_>) -> rusqlite::Result<LiveRule> {
    Ok(LiveRule {
        id: r.get(0)?,
        origin: r.get(1)?,
        pattern: r.get(2)?,
        created_at: r.get(3)?,
        deleting: r.get(4)?,
    })
}

fn rules_in(c: &Connection, origin: &str) -> Result<Vec<LiveRule>> {
    let mut st = c.prepare_cached(RULES_OF_ORIGIN)?;
    let rules = st
        .query_map(params![origin], row_to_rule)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rules)
}

fn rule_by_id(c: &Connection, id: &str) -> Result<Option<LiveRule>> {
    Ok(c.query_row(
        &format!("{RULE_COLUMNS} WHERE id = ?1"),
        params![id],
        row_to_rule,
    )
    .optional()?)
}

/// The `live.rule` event of rule `r` for `op` (`set` or `delete`): the
/// rule's ID and op, then its fields (spec §6.3).
fn rule_record(r: &LiveRule, op: &str, at: &str) -> AuditRecord {
    let mut rec = AuditRecord::new(AuditKind::LiveRule, at)
        .with("rule_id", r.id.as_str())
        .with("op", op)
        .with("origin", r.origin.as_str())
        .with("pattern", r.pattern.as_str())
        .with("created_at", r.created_at.as_str())
        .with("deleting", r.deleting);
    rec.ids.origin = Some(r.origin.clone());
    rec
}

/// Where a page key's comments go: the canonical page of the rule that maps
/// it, or the key itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The live page's key.
    pub key: PageKey,
    /// The path the URL named, when a rule mapped it to another path.
    pub live_path: Option<String>,
    /// The rule that mapped it (or whose canonical page it is).
    pub rule: Option<LiveRule>,
}

/// A live page of a site, with its title, current version and threads
/// (resolved ones too, oldest first).
#[derive(Clone, Debug)]
pub struct SitePage {
    pub page: LivePage,
    pub title: String,
    pub current_version: u32,
    pub threads: Vec<Thread>,
    /// A joined origin's page whose threads a join has not re-filed onto
    /// the site's page of its path yet (spec §7.2).
    pub pending: bool,
}

/// One thread to re-file: where on its new page it now is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refile {
    pub thread_id: String,
    /// The thread's path, when it is not its new page's path.
    pub live_path: Option<String>,
    /// The thread's route on its new page.
    pub route: Option<String>,
}

/// Who re-files threads, and why: `by` is `viewer:<public ID>` of the
/// owner; `kind` is [`KIND_MOVE`], [`KIND_MERGE`] or [`KIND_UNMERGE`], with
/// the rule for the last two.
#[derive(Clone, Debug)]
pub struct MoveBy {
    pub by: String,
    pub kind: &'static str,
    pub rule_id: Option<String>,
}

/// One re-filed thread: its ID, the page it left and the page it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub thread_id: String,
    pub from: String,
    pub to: String,
}

/// What [`Store::refile_threads`] did.
#[derive(Clone, Debug, Default)]
pub struct Refiled {
    /// Each thread it re-filed (its page is unchanged when only its path
    /// or route changed).
    pub moved: Vec<Moved>,
    /// The versions it wrote, oldest first per page.
    pub versions: Vec<Version>,
    /// Threads of the call left for a later one ([`MAX_STAGE_BYTES`]).
    pub deferred: usize,
}

/// A thread's re-filing, as planned.
struct Plan {
    tid: String,
    from: String,
    from_url: String,
    to: LivePage,
    version_n: u32,
    anchor: Anchor,
    has_clip: bool,
    live_path: Option<String>,
    route: Option<String>,
}

/// The files of version `n` of artifact `aid`, as its `files_json` and
/// parsed.
fn version_files(
    tx: &Connection,
    aid: &str,
    n: u32,
) -> Result<(String, BTreeMap<String, serde_json::Value>)> {
    let files_json: String = tx.query_row(
        "SELECT files_json FROM versions WHERE artifact_id = ?1 AND n = ?2",
        params![aid, n],
        |r| r.get(0),
    )?;
    let files = serde_json::from_str(&files_json).map_err(|_| CoreError::Corrupt {
        artifact_id: aid.to_string(),
        column: "files_json",
        version: Some(n),
    })?;
    Ok((files_json, files))
}

/// The URL of a thread at `path` (or its page's path) with `route`.
fn thread_url(page: &LivePage, live_path: Option<&str>, route: Option<&str>) -> String {
    format!(
        "{}{}{}",
        page.origin,
        live_path.unwrap_or(&page.path),
        route.unwrap_or("")
    )
}

fn plan_refile(
    c: &Connection,
    targets: &HashMap<String, LivePage>,
    moves: &[(String, Refile)],
) -> Result<Vec<Plan>> {
    let mut out = Vec::new();
    for (to, m) in moves {
        let to = targets.get(to).ok_or(CoreError::NotFound)?;
        let row: Option<(String, u32, String, bool, Option<String>)> = c
            .query_row(
                "SELECT t.artifact_id, t.version_n, t.anchor_json, t.has_clip, t.live_path
                 FROM threads t JOIN artifacts a ON a.id = t.artifact_id
                 WHERE t.id = ?1 AND a.deleted_at IS NULL
                 UNION ALL
                 SELECT t.artifact_id, t.version_n, t.anchor_json, t.has_clip, t.live_path
                 FROM thread_summaries t JOIN artifacts a ON a.id = t.artifact_id
                 WHERE t.thread_id = ?1 AND a.deleted_at IS NULL",
                params![m.thread_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((from, version_n, anchor_json, has_clip, live_path)) = row else {
            return Err(CoreError::NotFound);
        };
        // Still crossing from an earlier re-filing: the caller carries it
        // first (crate::thread_transfer).
        if super::thread_transfer::pending_in(c, &m.thread_id)? {
            return Err(CoreError::Conflict { current: 0 });
        }
        let Some(page) = super::live::live_page_of_conn(c, &from)? else {
            return Err(CoreError::invalid(
                "not_live",
                format!("thread {} is not on a live page", m.thread_id),
            ));
        };
        // Within one site, joined origins included (spec §7.2).
        if super::joined::site_key(c, &page.origin)? != super::joined::site_key(c, &to.origin)? {
            return Err(CoreError::invalid(
                "cross_origin",
                "a thread moves only to a page of its own site",
            ));
        }
        let anchor: Anchor =
            serde_json::from_str(&anchor_json).map_err(|_| CoreError::Corrupt {
                artifact_id: from.clone(),
                column: "anchor_json",
                version: Some(version_n),
            })?;
        if from == to.artifact_id && live_path == m.live_path && anchor.route == m.route {
            continue;
        }
        out.push(Plan {
            tid: m.thread_id.clone(),
            from_url: thread_url(&page, live_path.as_deref(), anchor.route.as_deref()),
            from,
            to: to.clone(),
            version_n,
            anchor,
            has_clip,
            live_path: m.live_path.clone(),
            route: m.route.clone(),
        });
    }
    Ok(out)
}

/// A version's copy onto its new page, planned outside the writer: what
/// `src`'s version `n` becomes (the page's own restore when `src` is the
/// page), written to the content store just before the writer is taken.
struct StagedCopy {
    src: (String, u32),
    /// The paths copied.
    paths: Vec<String>,
    /// The source's files, each with its hash.
    files_json: String,
    /// The copy's content hash: the same files, so the source's manifest.
    content_sha256: Option<String>,
    note: Option<String>,
}

/// What re-filing threads onto one page needs, prepared outside the
/// writer: the page's current version then, each thread's version links
/// then, the source versions the page already holds (same bytes), and the
/// copies staged for the rest (the restore of `current` last).
struct GroupStage {
    to: LivePage,
    current: u32,
    links: HashMap<String, Vec<(String, u32, String, String)>>,
    reuse: HashMap<(String, u32), u32>,
    copies: Vec<StagedCopy>,
}

/// The metadata staging reads in one go: the page's current version and
/// every version's `files_json` and note, each thread's links, and each
/// needed source version's `files_json`.
struct StageMeta {
    current: u32,
    versions: Vec<(u32, String, Option<String>)>,
    links: HashMap<String, Vec<(String, u32, String, String)>>,
    needed: BTreeMap<(String, u32), String>,
}

fn stage_meta(c: &Connection, to: &LivePage, plans: &[&Plan]) -> Result<StageMeta> {
    let current: u32 = c.query_row(
        "SELECT current_version FROM artifacts WHERE id = ?1",
        params![to.artifact_id],
        |r| r.get(0),
    )?;
    let versions = {
        let mut q = c.prepare_cached(
            "SELECT n, files_json, note FROM versions WHERE artifact_id = ?1 ORDER BY n DESC",
        )?;
        q.query_map(params![to.artifact_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut links = HashMap::new();
    let mut needed = BTreeMap::new();
    for p in plans.iter().filter(|p| p.from != to.artifact_id) {
        let ls = read_links(c, &p.tid)?;
        let mut srcs = vec![(p.from.clone(), p.version_n)];
        srcs.extend(ls.iter().map(|(a, n, _, _)| (a.clone(), *n)));
        for (a, n) in srcs {
            if !needed.contains_key(&(a.clone(), n)) {
                let (json, _) = version_files(c, &a, n)?;
                needed.insert((a, n), json);
            }
        }
        links.insert(p.tid.clone(), ls);
    }
    Ok(StageMeta {
        current,
        versions,
        links,
        needed,
    })
}

fn read_links(c: &Connection, tid: &str) -> Result<Vec<(String, u32, String, String)>> {
    let mut q = c.prepare_cached(LINKS_OF_THREAD)?;
    let mut ls: Vec<(String, u32, String, String)> = q
        .query_map(params![tid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    ls.sort();
    Ok(ls)
}

/// The files of a version, from its `files_json`.
fn paths_of(json: &str) -> Result<Vec<String>> {
    let files: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(json).map_err(|_| CoreError::Corrupt {
            artifact_id: String::new(),
            column: "files_json",
            version: None,
        })?;
    Ok(files.into_keys().collect())
}

/// Plans the copy of version `n` of `src` (whose `files_json` is `json`)
/// onto a page, with each file's hash and the content hash (a file
/// recorded without a hash is hashed from its bytes, and the copy's
/// `files_json` records that hash).
async fn stage_copy(
    st: &Store,
    (src, n): (&str, u32),
    json: &str,
    note: Option<String>,
) -> Result<StagedCopy> {
    let src_id = ArtifactId::parse(src)?;
    let mut files: BTreeMap<String, FileMeta> =
        serde_json::from_str(json).map_err(|_| CoreError::Corrupt {
            artifact_id: src.to_string(),
            column: "files_json",
            version: Some(n),
        })?;
    for (path, meta) in &mut files {
        if meta.sha256.is_none() {
            let bytes = st
                .content
                .read_file(&src_id, n, path)
                .await?
                .ok_or_else(|| clax_core::content::missing(&src_id, n, path))?;
            meta.sha256 = Some(sha256_hex(&bytes));
        }
    }
    Ok(StagedCopy {
        src: (src.to_string(), n),
        paths: files.keys().cloned().collect(),
        files_json: serde_json::to_string(&files).expect("serialisable map"),
        content_sha256: content_manifest_sha256(&files),
        note,
    })
}

/// Prepares, outside the writer, the re-filing of `plans` onto `to`: which
/// versions the page already holds, and the copies of the rest, then (when
/// copies were made onto a page that existed) of its current version, so
/// what it showed stays current.
async fn stage_group(
    st: &Store,
    to: &LivePage,
    plans: &[&Plan],
    fresh: &[String],
) -> Result<GroupStage> {
    let meta = st.with_read(|c| stage_meta(c, to, plans))?;
    let to_id = ArtifactId::parse(&to.artifact_id)?;
    let mut reuse = HashMap::new();
    let mut copies = Vec::new();
    for ((src, n), json) in &meta.needed {
        let mut same = None;
        for (m, j, _) in &meta.versions {
            if j == json
                && same_bytes(st, (src, *n), (&to_id, *m), json)
                    .await
                    .unwrap_or(false)
            {
                same = Some(*m);
                break;
            }
        }
        match same {
            Some(m) => {
                reuse.insert((src.clone(), *n), m);
            }
            None => copies.push(stage_copy(st, (src, *n), json, Some(MOVED_NOTE.into())).await?),
        }
    }
    let shown = meta.versions.iter().find(|(m, _, _)| *m == meta.current);
    if !copies.is_empty()
        && !fresh.contains(&to.artifact_id)
        && let Some((_, json, note)) = shown
    {
        copies.push(stage_copy(st, (&to.artifact_id, meta.current), json, note.clone()).await?);
    }
    Ok(GroupStage {
        to: to.clone(),
        current: meta.current,
        links: meta.links,
        reuse,
        copies,
    })
}

/// Whether version `n` of `src` and version `m` of `to`, both with files
/// `json`, hold the same bytes.
async fn same_bytes(
    st: &Store,
    (src, n): (&str, u32),
    (to, m): (&ArtifactId, u32),
    json: &str,
) -> Result<bool> {
    let src = ArtifactId::parse(src)?;
    for path in paths_of(json)? {
        let a = st.content.read_file(&src, n, &path).await?;
        let b = st.content.read_file(to, m, &path).await?;
        if a.is_none() || a != b {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The source versions a re-filing may stage in one request, by their size:
/// past this, the rest of a batch waits for the next request.
pub const MAX_STAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Records version `n` of page `to` (artifact `a`), just copied from source
/// version `src`, as `live.snapshot` under `ctx`: the copy's files, the
/// source's addresses, and `source` naming the version it was copied from.
fn record_copy(
    tx: &rusqlite::Transaction<'_>,
    st: &Store,
    ctx: &AuditCtx,
    a: &clax_core::model::Artifact,
    to: &LivePage,
    n: u32,
    src: &(String, u32),
) -> Result<()> {
    let mut v = tx.query_row(
        &format!(
            "{} WHERE artifact_id = ?1 AND n = ?2",
            super::artifacts::SELECT_VERSION
        ),
        params![to.artifact_id, n],
        super::artifacts::row_to_version,
    )??;
    let mut stmt = tx.prepare_cached(
        "SELECT thread_id FROM version_threads WHERE artifact_id = ?1 AND version_n = ?2
         ORDER BY created_at, rowid",
    )?;
    v.addresses = stmt
        .query_map(params![src.0, src.1], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut rec = super::artifacts::version_record(a, &v, &[], Some(false), Some(to)).with(
        "source",
        serde_json::json!({"artifact_id": src.0, "n": src.1}),
    );
    rec.ids.artifact2 = Some(src.0.clone());
    st.record_audit(tx, ctx, rec)?;
    Ok(())
}

/// Re-files the planned threads, in one transaction on the writer, with the
/// work staged beforehand: each page must still be at the version staging
/// saw and each thread on its page with the links staging saw (else
/// `Conflict`, and the caller stages again); the staged copies, already
/// written as the versions numbered from there ([`Store::place_copies`]),
/// have their rows inserted; then
/// each thread names its versions, takes its pending address, pick and
/// watchers along, and its move is recorded.
fn commit_refile(
    tx: &rusqlite::Transaction<'_>,
    st: &Store,
    ctx: &AuditCtx,
    plans: &[Plan],
    stages: &mut [GroupStage],
    how: &MoveBy,
) -> Result<Vec<(String, u32)>> {
    let now = st.now();
    let conflict = || CoreError::Conflict { current: 0 };
    let mut written = Vec::new();
    for g in stages.iter_mut() {
        let to = g.to.clone();
        let current: u32 = tx.query_row(
            "SELECT current_version FROM artifacts WHERE id = ?1",
            params![to.artifact_id],
            |r| r.get(0),
        )?;
        if current != g.current {
            return Err(conflict());
        }
        let group: Vec<&Plan> = plans
            .iter()
            .filter(|p| p.to.artifact_id == to.artifact_id)
            .collect();
        for p in &group {
            let from: Option<String> = tx
                .query_row(
                    "SELECT artifact_id FROM thread_facts WHERE id = ?1",
                    params![p.tid],
                    |r| r.get(0),
                )
                .optional()?;
            if from.as_deref() != Some(p.from.as_str())
                || super::thread_transfer::pending_in(tx, &p.tid)?
            {
                return Err(conflict());
            }
            if p.from != to.artifact_id
                && g.links.get(&p.tid).map(Vec::as_slice)
                    != Some(read_links(tx, &p.tid)?.as_slice())
            {
                return Err(conflict());
            }
        }
        let mut map = g.reuse.clone();
        let mut n = current;
        let page = if g.copies.is_empty() {
            None
        } else {
            Some(tx.query_row(
                &format!("{} WHERE id = ?1", super::artifacts::SELECT),
                params![to.artifact_id],
                super::artifacts::row_to_artifact,
            )??)
        };
        for copy in g.copies.drain(..) {
            n += 1;
            tx.execute(
                "INSERT INTO versions (artifact_id, n, label, created_at, session_id, files_json, note,
                    content_sha256, capabilities_json)
                 VALUES (?1, ?2, NULL, ?3, NULL, ?4, ?5, ?6,
                         (SELECT capabilities_json FROM artifacts WHERE id = ?1))",
                params![to.artifact_id, n, now, copy.files_json, copy.note, copy.content_sha256],
            )?;
            if let Some(a) = &page {
                record_copy(tx, st, ctx, a, &to, n, &copy.src)?;
            }
            if copy.src.0 != to.artifact_id {
                map.insert(copy.src, n);
            }
            written.push((to.artifact_id.clone(), n));
        }
        if n != current {
            tx.execute(
                "UPDATE artifacts SET current_version = ?2, updated_at = ?3 WHERE id = ?1",
                params![to.artifact_id, n, now],
            )?;
        }
        for p in group {
            let mut carried = Vec::new();
            let mut version_n = p.version_n;
            // Both pages' threads are the instance's: the thread's rows are
            // rewritten here; else they cross between the two pages' stores
            // after this commits (crate::thread_transfer).
            let in_place = !super::thread_rows::moved_in(tx, &p.from)?
                && !super::thread_rows::moved_in(tx, &to.artifact_id)?;
            let mut relinked = None;
            if p.from != to.artifact_id {
                version_n = *map
                    .get(&(p.from.clone(), p.version_n))
                    .ok_or_else(conflict)?;
                let mut renumbered = Vec::new();
                if in_place {
                    tx.execute(
                        "DELETE FROM version_threads WHERE thread_id = ?1",
                        params![p.tid],
                    )?;
                }
                for (a, ln, source, at) in g.links.remove(&p.tid).unwrap_or_default() {
                    let m = *map.get(&(a, ln)).ok_or_else(conflict)?;
                    renumbered.push((ln, m));
                    if in_place {
                        tx.execute(
                            "INSERT OR IGNORE INTO version_threads
                                (artifact_id, version_n, thread_id, source, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![to.artifact_id, m, p.tid, source, at],
                        )?;
                    }
                }
                relinked = Some(renumbered);
                if in_place {
                    tx.execute(PENDING_TO, params![p.tid, to.artifact_id])?;
                    tx.execute(PICKS_TO, params![p.tid, to.artifact_id])?;
                    tx.execute(PICKS_LEFT, params![p.tid, to.artifact_id])?;
                }
                // Its agents keep hearing of it on its new page.
                carried = carry_watches(tx, WATCHES_TO, &p.from, &to.artifact_id, &now)?;
                carried.extend(carry_watches(
                    tx,
                    TARGETS_TO,
                    &p.tid,
                    &to.artifact_id,
                    &now,
                )?);
                super::inbox::thread_moved(tx, &p.tid, &to.artifact_id)?;
                // Its questions, its approval requests, and a session's
                // last delivery from it, are about its new page.
                tx.execute(
                    super::questions::MOVE_THREAD,
                    params![p.tid, to.artifact_id],
                )?;
                tx.execute(
                    "UPDATE approval_requests SET artifact_id = ?2 WHERE thread_id = ?1",
                    params![p.tid, to.artifact_id],
                )?;
                tx.execute(
                    "UPDATE sessions SET delivered_artifact_id = ?2 WHERE delivered_thread_id = ?1",
                    params![p.tid, to.artifact_id],
                )?;
            }
            let key = PageKey {
                origin: to.origin.clone(),
                path: p.live_path.clone().unwrap_or_else(|| to.path.clone()),
            };
            let watching = materialize(tx, &to.artifact_id, &key, &now)?;
            let mut anchor = p.anchor.clone();
            anchor.route = p.route.clone();
            let anchor_json = serde_json::to_string(&anchor).expect("anchors serialise");
            let move_id = new_ulid();
            let to_url = thread_url(&to, p.live_path.as_deref(), p.route.as_deref());
            if in_place {
                tx.execute(
                    "UPDATE threads SET artifact_id = ?2, version_n = ?3, anchor_json = ?4,
                        live_path = ?5 WHERE id = ?1",
                    params![p.tid, to.artifact_id, version_n, anchor_json, p.live_path],
                )?;
                tx.execute(
                    "INSERT INTO thread_moves (id, thread_id, from_artifact_id, from_url,
                        to_artifact_id, to_url, moved_by, kind, rule_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        move_id,
                        p.tid,
                        p.from,
                        p.from_url,
                        to.artifact_id,
                        to_url,
                        how.by,
                        how.kind,
                        how.rule_id,
                        now
                    ],
                )?;
            } else {
                let rewrite = super::thread_transfer::Rewrite {
                    to: to.artifact_id.clone(),
                    version_n,
                    anchor_json,
                    live_path: p.live_path.clone(),
                    versions: relinked,
                    moved: super::thread_transfer::MoveRow {
                        id: move_id.clone(),
                        from_artifact_id: p.from.clone(),
                        from_url: p.from_url.clone(),
                        to_artifact_id: to.artifact_id.clone(),
                        to_url: to_url.clone(),
                        moved_by: how.by.clone(),
                        kind: how.kind.to_string(),
                        rule_id: how.rule_id.clone(),
                        created_at: now.clone(),
                    },
                };
                super::thread_transfer::plan_in(tx, &p.tid, &p.from, &rewrite, &now)?;
            }
            let rec = move_record(&MoveFacts {
                at: &now,
                move_id: &move_id,
                thread_id: &p.tid,
                from: &p.from,
                from_url: &p.from_url,
                to: &to.artifact_id,
                to_url: &to_url,
                kind: how.kind,
                rule_id: how.rule_id.as_deref(),
                origin: Some(&to.origin),
            });
            st.record_audit(tx, ctx, rec)?;
            // The watches the move made, after it.
            for (sid, armed, source) in carried {
                st.record_page_watches(
                    tx,
                    ctx,
                    &to.artifact_id,
                    &[(sid, armed, Wrote::Inserted)],
                    &source,
                    Some(Cause::Move(&move_id)),
                )?;
            }
            st.record_page_watches(
                tx,
                ctx,
                &to.artifact_id,
                &watching,
                "scope",
                Some(Cause::Scope),
            )?;
        }
    }
    Ok(written)
}

/// Candidates of a rule application or un-merge: each thread's ID, page,
/// `live_path` and route.
type Candidate = (String, String, Option<String>, Option<String>);

pub(super) fn candidates(c: &Connection, sql: &str, arg: &str) -> Result<Vec<Candidate>> {
    let mut st = c.prepare_cached(sql)?;
    let rows = st
        .query_map(params![arg], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut kept = Vec::with_capacity(rows.len());
    for row in rows {
        // A thread a re-filing is still carrying is re-filed already
        // (crate::thread_transfer).
        if !super::thread_transfer::pending_in(c, &row.0)? {
            kept.push(row);
        }
    }
    Ok(kept
        .into_iter()
        .map(|(id, aid, live_path, anchor)| {
            let route = serde_json::from_str::<Anchor>(&anchor)
                .ok()
                .and_then(|a| a.route);
            (id, aid, live_path, route)
        })
        .collect())
}

/// One thread move, as `thread.move` records it.
pub(super) struct MoveFacts<'a> {
    pub at: &'a str,
    pub move_id: &'a str,
    pub thread_id: &'a str,
    pub from: &'a str,
    pub from_url: &'a str,
    pub to: &'a str,
    pub to_url: &'a str,
    pub kind: &'a str,
    pub rule_id: Option<&'a str>,
    /// The live-page origin of the target page.
    pub origin: Option<&'a str>,
}

/// The `thread.move` record of a move (audit spec §6.3): `artifact_id` the
/// source, `artifact2_id` the target.
pub(super) fn move_record(m: &MoveFacts<'_>) -> AuditRecord {
    let mut rec = AuditRecord::new(AuditKind::ThreadMove, m.at)
        .with("from_artifact_id", m.from)
        .with("from_url", m.from_url)
        .with("to_artifact_id", m.to)
        .with("to_url", m.to_url)
        .with("move_kind", m.kind)
        .with("rule_id", m.rule_id)
        .with("move_id", m.move_id);
    rec.ids.artifact = Some(m.from.to_string());
    rec.ids.artifact2 = Some(m.to.to_string());
    rec.ids.thread = Some(m.thread_id.to_string());
    rec.ids.origin = m.origin.map(str::to_string);
    rec
}

impl Store {
    /// The merge rules of `origin` in force, oldest first.
    ///
    /// # Errors
    /// Database errors only.
    pub fn live_rules(&self, origin: &str) -> Result<Vec<LiveRule>> {
        self.with_read(|c| rules_in(c, origin))
    }

    /// The rule `id`, in force or being deleted.
    ///
    /// # Errors
    /// Database errors only.
    pub fn live_rule(&self, id: &str) -> Result<Option<LiveRule>> {
        self.with_read(|c| rule_by_id(c, id))
    }

    /// Adds the rule `pattern` to `origin`; a rule already there is answered
    /// as it is (`false`: not new), and one being deleted is put back in
    /// force. A new rule, or one put back, records `live.rule` (op `set`)
    /// under `ctx`.
    ///
    /// # Errors
    /// `too_many_rules` past [`MAX_RULES`] rules in force for the origin.
    pub fn add_live_rule(
        &self,
        ctx: &AuditCtx,
        origin: &str,
        pattern: &PathPattern,
    ) -> Result<(LiveRule, bool)> {
        self.with_tx(|tx| {
            // A joined site's rules are its key's (spec §7.2).
            let origin = &super::joined::site_key(tx, origin)?;
            let old = tx
                .query_row(
                    &format!("{RULE_COLUMNS} WHERE origin = ?1 AND pattern = ?2"),
                    params![origin, pattern.as_str()],
                    row_to_rule,
                )
                .optional()?;
            if let Some(mut r) = old {
                if r.deleting {
                    tx.execute(
                        "UPDATE live_rules SET deleted_at = NULL WHERE id = ?1",
                        params![r.id],
                    )?;
                    r.deleting = false;
                    self.record_audit(tx, ctx, rule_record(&r, "set", &self.now()))?;
                }
                return Ok((r, false));
            }
            if rules_in(tx, origin)?.len() >= MAX_RULES {
                return Err(CoreError::invalid(
                    "too_many_rules",
                    format!("an origin holds at most {MAX_RULES} rules"),
                ));
            }
            let r = LiveRule {
                id: new_ulid(),
                origin: origin.to_string(),
                pattern: pattern.as_str().to_string(),
                created_at: self.now(),
                deleting: false,
            };
            tx.execute(
                "INSERT INTO live_rules (id, origin, pattern, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![r.id, r.origin, r.pattern, r.created_at],
            )?;
            self.record_audit(tx, ctx, rule_record(&r, "set", &self.now()))?;
            Ok((r, true))
        })
    }

    /// Takes the rule `id` out of force (it maps nothing from now on) while
    /// its threads are moved back ([`Store::unmerge_candidates`]); `None`
    /// when there is no such rule. Taking it out of force records
    /// `live.rule` (op `delete`) under `ctx`; a rule already being deleted
    /// records nothing.
    ///
    /// # Errors
    /// Database errors only.
    pub fn mark_rule_deleted(&self, ctx: &AuditCtx, id: &str) -> Result<Option<LiveRule>> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "UPDATE live_rules SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![id, self.now()],
            )?;
            let rule = rule_by_id(tx, id)?;
            if n > 0
                && let Some(r) = &rule
            {
                self.record_audit(tx, ctx, rule_record(r, "delete", &self.now()))?;
            }
            Ok(rule)
        })
    }

    /// Removes the rule `id` for good, once its threads are moved back,
    /// unless a re-add put it back in force meanwhile; whether it did.
    /// Removing it records `live.rule` (op `drop`) under `ctx`.
    ///
    /// # Errors
    /// Database errors only.
    pub fn drop_rule(&self, ctx: &AuditCtx, id: &str) -> Result<bool> {
        self.with_tx(|tx| {
            // Only while still being deleted: a re-add meanwhile put it
            // back in force.
            let gone = tx
                .query_row(
                    "DELETE FROM live_rules WHERE id = ?1 AND deleted_at IS NOT NULL
                     RETURNING id, origin, pattern, created_at, deleted_at IS NOT NULL",
                    params![id],
                    row_to_rule,
                )
                .optional()?;
            match gone {
                Some(r) => {
                    self.record_audit(tx, ctx, rule_record(&r, "drop", &self.now()))?;
                    Ok(true)
                }
                None => Ok(false),
            }
        })
    }

    /// Where `key`'s comments go: the canonical page of the rule of its
    /// origin's site that maps its path ([`resolve_with`]), or `key` itself,
    /// keyed by its site's key (spec §7.2).
    ///
    /// # Errors
    /// Database errors only.
    pub fn resolve_live_key(&self, key: &PageKey) -> Result<Resolved> {
        let (rules, origin) = self.with_read(|c| {
            Ok((
                rules_in(c, &key.origin)?,
                super::joined::site_key(c, &key.origin)?,
            ))
        })?;
        let key = PageKey {
            origin,
            path: key.path.clone(),
        };
        Ok(resolve_with(&rules, &key))
    }

    /// Of `threads`, those on a live page of `origin` made at `path` (their
    /// `live_path`, else their page's path): the pending addresses a
    /// snapshot of that path may settle.
    ///
    /// # Errors
    /// Database errors only.
    pub fn pending_at_path(
        &self,
        threads: &[String],
        origin: &str,
        path: &str,
    ) -> Result<Vec<String>> {
        if threads.is_empty() {
            return Ok(Vec::new());
        }
        self.with_read(|c| {
            let mut st = c.prepare_cached(PENDING_AT_PATH)?;
            let ids = st
                .query_map(
                    params![super::feedback::id_array(threads), origin, path],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
    }

    /// Every live page of `origin` with its threads.
    ///
    /// # Errors
    /// Database errors only.
    pub fn site_pages(&self, origin: &str) -> Result<Vec<SitePage>> {
        self.with_read(|c| {
            let mut pages: Vec<(LivePage, String, u32, bool)> = Vec::new();
            for (sql, pending) in [(SITE_PAGES, false), (PENDING_SITE_PAGES, true)] {
                let mut st = c.prepare_cached(sql)?;
                for row in st.query_map(params![origin], |r| {
                    Ok((
                        LivePage {
                            artifact_id: r.get(0)?,
                            origin: r.get(1)?,
                            path: r.get(2)?,
                        },
                        r.get(3)?,
                        r.get(4)?,
                        pending,
                    ))
                })? {
                    pages.push(row?);
                }
            }
            let ids: Vec<String> = pages.iter().map(|p| p.0.artifact_id.clone()).collect();
            let mut by_page: HashMap<String, Vec<Thread>> = HashMap::new();
            for t in threads_of_many(c, &ids)? {
                by_page.entry(t.artifact_id.clone()).or_default().push(t);
            }
            Ok(pages
                .into_iter()
                .map(|(page, title, current_version, pending)| SitePage {
                    pending,
                    threads: by_page.remove(&page.artifact_id).unwrap_or_default(),
                    page,
                    title,
                    current_version,
                })
                .collect())
        })
    }

    /// The first `limit` threads of live pages of `rule`'s origin that the
    /// rule (in force) now maps and that are not on its canonical page yet,
    /// oldest first: each whose path (its `live_path`, else its page's) the
    /// rule wins ([`resolve_with`]), placed on the canonical page; and how
    /// many more there are.
    ///
    /// # Errors
    /// Database errors only.
    pub fn merge_candidates(&self, rule: &LiveRule, limit: usize) -> Result<(Vec<Refile>, usize)> {
        let rules = self.live_rules(&rule.origin)?;
        let all: Vec<Refile> = self.with_read(|c| {
            let pages: HashMap<String, String> = {
                let mut st = c.prepare_cached(PAGES_OF_ORIGIN)?;
                st.query_map(params![rule.origin], |r| Ok((r.get(0)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?
            };
            let ids: Vec<String> = pages.keys().cloned().collect();
            let mut out = Vec::new();
            for (tid, aid, live_path, route) in
                candidates(c, REFILE_CANDIDATES, &super::feedback::id_array(&ids))?
            {
                let Some(page_path) = pages.get(&aid) else {
                    continue;
                };
                if *page_path == rule.pattern {
                    continue;
                }
                let key = PageKey {
                    origin: rule.origin.clone(),
                    path: live_path.unwrap_or_else(|| page_path.clone()),
                };
                let r = resolve_with(&rules, &key);
                if r.rule.as_ref().map(|r| &r.id) == Some(&rule.id) {
                    out.push(Refile {
                        thread_id: tid,
                        live_path: r.live_path,
                        route,
                    });
                }
            }
            Ok(out)
        })?;
        let remaining = all.len().saturating_sub(limit);
        Ok((all.into_iter().take(limit).collect(), remaining))
    }

    /// The first `limit` threads of `rule`'s (being deleted) canonical page
    /// made at another path than the pattern's own ([`TO_UNMERGE`]), each
    /// with the page key of that path under the rules still in force (its
    /// own page again, unless another rule maps it) and its place there;
    /// and how many more there are. A thread made at, or moved onto, the
    /// pattern's own path stays.
    ///
    /// # Errors
    /// Database errors only.
    pub fn unmerge_candidates(
        &self,
        rule: &LiveRule,
        limit: usize,
    ) -> Result<(Vec<(PageKey, Refile)>, usize)> {
        let rules = self.live_rules(&rule.origin)?;
        let canonical = PageKey {
            origin: rule.origin.clone(),
            path: rule.pattern.clone(),
        };
        let Some(canonical) = self.find_live_page(&canonical)? else {
            return Ok((Vec::new(), 0));
        };
        let all: Vec<(PageKey, Refile)> = self.with_read(|c| {
            let mut out = Vec::new();
            for (tid, aid, live_path, route) in candidates(c, TO_UNMERGE, &canonical.artifact_id)? {
                let Some(page) = super::live::live_page_of_conn(c, &aid)? else {
                    continue;
                };
                let key = PageKey {
                    origin: page.origin.clone(),
                    path: live_path.unwrap_or_else(|| page.path.clone()),
                };
                let r = resolve_with(&rules, &key);
                if r.key.path == page.path {
                    continue;
                }
                out.push((
                    r.key,
                    Refile {
                        thread_id: tid,
                        live_path: r.live_path,
                        route,
                    },
                ));
            }
            Ok(out)
        })?;
        let remaining = all.len().saturating_sub(limit);
        Ok((all.into_iter().take(limit).collect(), remaining))
    }

    /// Re-files threads (spec 2026-10-05-chrome-overlay-design §7.1): each
    /// of `moves` under its live page, placed as its [`Refile`] says, its
    /// move recorded as `how` says. A thread already where its `Refile` puts
    /// it is left alone. `fresh` names pages made for this re-filing.
    ///
    /// A thread changing page keeps its comments, sends, feedback and
    /// history; its snapshot version, and each version that addressed it,
    /// becomes a version of the new page: one the page already holds with
    /// the same bytes, else a copy written as a new version noted
    /// [`MOVED_NOTE`] (one per source version, whatever number of threads
    /// name it), and the thread names those; its pending address, pick and
    /// clip follow it, and so do its agents: the sessions watching the page
    /// it left, it was sent to, or with feedback of it not yet acknowledged,
    /// watch the new page too, as do the scope watches covering its path.
    /// When a page that existed got copies, the version current before them
    /// is written once more on top, with its own note, so what the page
    /// showed stays current.
    ///
    /// Comparing files happens before the writer is taken, and copying them
    /// (and the threads' clips) too, under the target pages' content locks,
    /// as each version write does (see the content module's Ordering); the
    /// writer is held only to check that nothing changed and insert the
    /// rows, and a failure removes the copies written. A moved thread's clip
    /// leaves its old page once the re-filing commits.
    /// The source versions one call stages are bounded by
    /// [`MAX_STAGE_BYTES`]: past them, the remaining threads are left as
    /// they are and counted in [`Refiled::deferred`] (at least one thread is
    /// always re-filed). The re-filing is one transaction: on failure
    /// nothing of it is left.
    ///
    /// # Errors
    /// `NotFound` for a missing thread or page; `not_live` for a thread not
    /// on a live page; `cross_origin` for a thread of another origin;
    /// `Conflict` when the threads or pages keep changing under the move.
    ///
    /// Each version copied onto a page is recorded, in the re-filing's
    /// transaction, as `live.snapshot` under `ctx`, with the source's
    /// addresses and a `source` naming the version it copies.
    pub fn refile_threads(
        &self,
        ctx: &AuditCtx,
        moves: &[(String, Refile)],
        how: &MoveBy,
        fresh: &[String],
    ) -> Result<Refiled> {
        self.block_on(self.refile_threads_async(ctx, moves, how, fresh))
    }

    /// [`Store::refile_threads`], awaiting its content store.
    pub async fn refile_threads_async(
        &self,
        ctx: &AuditCtx,
        moves: &[(String, Refile)],
        how: &MoveBy,
        fresh: &[String],
    ) -> Result<Refiled> {
        let mut targets: HashMap<String, LivePage> = HashMap::new();
        for (to, _) in moves {
            if !targets.contains_key(to) {
                let p = self
                    .live_page_of(&ArtifactId::parse(to)?)?
                    .ok_or(CoreError::NotFound)?;
                targets.insert(to.clone(), p);
            }
        }
        for _ in 0..REFILE_ATTEMPTS {
            let mut plans = self.with_read(|c| plan_refile(c, &targets, moves))?;
            if plans.is_empty() {
                return Ok(Refiled::default());
            }
            let kept = self.with_read(|c| within_stage_budget(c, &plans))?;
            let deferred = plans.len() - kept;
            plans.truncate(kept);
            let mut stages = Vec::new();
            for p in &plans {
                if stages
                    .iter()
                    .any(|g: &GroupStage| g.to.artifact_id == p.to.artifact_id)
                {
                    continue;
                }
                let group: Vec<&Plan> = plans
                    .iter()
                    .filter(|q| q.to.artifact_id == p.to.artifact_id)
                    .collect();
                stages.push(stage_group(self, &p.to, &group, fresh).await?);
            }
            #[cfg(test)]
            if let Some(hook) = staged_hook(&self.home.db_path()) {
                hook();
            }
            let pages: Vec<ArtifactId> = stages
                .iter()
                .map(|g| ArtifactId::parse(&g.to.artifact_id))
                .collect::<Result<_>>()?;
            let _locks = self
                .lock_contents(&pages.iter().collect::<Vec<_>>())
                .await?;
            let clips = self.copy_clips(&plans).await?;
            let placed = match self.place_copies(&stages).await {
                Ok(placed) => placed,
                Err(e) => {
                    self.remove_clips(&clips).await;
                    match e {
                        CoreError::Conflict { .. } => continue,
                        e => return Err(e),
                    }
                }
            };
            let result = self.with_tx(|tx| commit_refile(tx, self, ctx, &plans, &mut stages, how));
            match result {
                Ok(written) => {
                    for (from, _, tid) in &clips {
                        if let Err(e) = self.content.delete_clip(from, tid).await {
                            tracing::warn!(
                                artifact = from.as_str(),
                                thread = tid,
                                error = %e,
                                "could not remove a moved thread's old clip"
                            );
                        }
                    }
                    let mut versions = Vec::new();
                    for (aid, n) in written {
                        if let Some(v) = self.get_version(&ArtifactId::parse(&aid)?, n)? {
                            versions.push(v);
                        }
                    }
                    let moved = plans
                        .into_iter()
                        .map(|p| Moved {
                            thread_id: p.tid,
                            from: p.from,
                            to: p.to.artifact_id,
                        })
                        .collect();
                    return Ok(Refiled {
                        moved,
                        versions,
                        deferred,
                    });
                }
                Err(e) => {
                    // Nothing committed: the versions and clips written go too.
                    self.remove_placed(&placed).await;
                    self.remove_clips(&clips).await;
                    if !matches!(e, CoreError::Conflict { .. }) {
                        return Err(e);
                    }
                }
            }
        }
        Err(CoreError::Conflict { current: 0 })
    }

    /// Writes each group's staged copies to the content store as the
    /// versions numbered from the page's current version at staging, with
    /// the pages' content locks held by the caller; returns the versions
    /// written. `Conflict` when a page has moved since staging. On any
    /// error nothing stays written.
    async fn place_copies(&self, stages: &[GroupStage]) -> Result<Vec<(ArtifactId, u32)>> {
        let mut placed = Vec::new();
        match self.place_copies_into(stages, &mut placed).await {
            Ok(()) => Ok(placed),
            Err(e) => {
                self.remove_placed(&placed).await;
                Err(e)
            }
        }
    }

    /// [`Store::place_copies`], pushing each version written to `placed`.
    async fn place_copies_into(
        &self,
        stages: &[GroupStage],
        placed: &mut Vec<(ArtifactId, u32)>,
    ) -> Result<()> {
        for g in stages.iter().filter(|g| !g.copies.is_empty()) {
            let to = ArtifactId::parse(&g.to.artifact_id)?;
            if let Some(current) = self.current_version_of(&to)?
                && current != g.current
            {
                return Err(CoreError::Conflict { current });
            }
            let mut n = g.current;
            for copy in &g.copies {
                n += 1;
                let src = ArtifactId::parse(&copy.src.0)?;
                let paths: Vec<&str> = copy.paths.iter().map(String::as_str).collect();
                self.content
                    .copy_version(&src, copy.src.1, &paths, &to, n)
                    .await?;
                placed.push((to.clone(), n));
            }
        }
        Ok(())
    }

    /// Copies the clip of each of `plans`' threads changing page onto its
    /// new page, with the pages' content locks held by the caller; returns
    /// each copied as `(old page, new page, thread ID)`. A thread whose
    /// clip bytes are missing has none copied. On any error nothing stays
    /// copied.
    async fn copy_clips(&self, plans: &[Plan]) -> Result<Vec<(ArtifactId, ArtifactId, String)>> {
        let mut copied = Vec::new();
        for p in plans
            .iter()
            .filter(|p| p.has_clip && p.from != p.to.artifact_id)
        {
            let copy = async {
                let from = ArtifactId::parse(&p.from)?;
                let to = ArtifactId::parse(&p.to.artifact_id)?;
                if let Some(bytes) = self.content.read_clip(&from, &p.tid).await? {
                    self.content.put_clip(&to, &p.tid, &bytes).await?;
                    copied.push((from, to, p.tid.clone()));
                }
                Ok::<(), CoreError>(())
            };
            if let Err(e) = copy.await {
                self.remove_clips(&copied).await;
                return Err(e);
            }
        }
        Ok(copied)
    }

    /// Removes the clips [`Store::copy_clips`] copied onto their new pages;
    /// one that cannot be removed is logged.
    async fn remove_clips(&self, copied: &[(ArtifactId, ArtifactId, String)]) {
        for (_, to, tid) in copied {
            if let Err(e) = self.content.delete_clip(to, tid).await {
                tracing::warn!(
                    artifact = to.as_str(),
                    thread = tid,
                    error = %e,
                    "could not remove a clip copied for a re-filing that failed"
                );
            }
        }
    }

    /// Removes the versions [`Store::place_copies`] wrote, which no row
    /// records, newest first (a content store removes only an artifact's
    /// newest version); one that cannot be removed is logged and left
    /// unrecorded.
    async fn remove_placed(&self, placed: &[(ArtifactId, u32)]) {
        for (id, n) in placed.iter().rev() {
            if let Err(e) = self.content.remove_version(id, *n).await {
                tracing::warn!(
                    artifact = id.as_str(),
                    n,
                    error = %e,
                    "could not remove an unrecorded version's files"
                );
            }
        }
    }
}

/// A hook run once staging is done and before the writer is taken, in
/// tests, by the store whose database is at its path (tests run in
/// parallel, each on its own store).
#[cfg(test)]
pub(crate) type StagedHook = std::sync::Arc<dyn Fn() + Send + Sync>;
#[cfg(test)]
static STAGED_HOOKS: std::sync::Mutex<Vec<(std::path::PathBuf, StagedHook)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
fn staged_hook(db: &std::path::Path) -> Option<StagedHook> {
    STAGED_HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(p, _)| p == db)
        .map(|(_, h)| h.clone())
}

/// Sets (or with `None` removes) the staging hook of `st`'s store.
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
pub(crate) fn set_staged_hook(st: &Store, hook: Option<StagedHook>) {
    let db = st.home().db_path();
    let mut hooks = STAGED_HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    hooks.retain(|(p, _)| *p != db);
    if let Some(h) = hook {
        hooks.push((db, h));
    }
}

/// How many of `plans`, in order, fit [`MAX_STAGE_BYTES`] by the sizes of
/// the source versions they name (at least one).
fn within_stage_budget(c: &Connection, plans: &[Plan]) -> Result<usize> {
    let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut total: u64 = 0;
    for (i, p) in plans.iter().enumerate() {
        if p.from == p.to.artifact_id {
            continue;
        }
        let mut srcs = vec![(p.from.clone(), p.version_n)];
        srcs.extend(
            read_links(c, &p.tid)?
                .into_iter()
                .map(|(a, n, _, _)| (a, n)),
        );
        for s in srcs {
            if seen.insert(s.clone()) {
                let (_, files) = version_files(c, &s.0, s.1)?;
                total += files
                    .values()
                    .filter_map(|f| f.get("size").and_then(serde_json::Value::as_u64))
                    .sum::<u64>();
            }
        }
        if total > MAX_STAGE_BYTES && i > 0 {
            return Ok(i);
        }
    }
    Ok(plans.len())
}

/// [`Store::resolve_live_key`] against `rules`, the origin's in force,
/// oldest first. A rule's own canonical path resolves to that rule's page,
/// whatever other rule matches it too.
pub fn resolve_with(rules: &[LiveRule], key: &PageKey) -> Resolved {
    let own = rules.iter().find(|r| r.pattern == key.path);
    match own.or_else(|| winning_rule(rules, |r| &r.pattern, &key.path)) {
        Some(r) => Resolved {
            key: PageKey {
                origin: key.origin.clone(),
                path: r.pattern.clone(),
            },
            live_path: (key.path != r.pattern).then(|| key.path.clone()),
            rule: Some(r.clone()),
        },
        None => Resolved {
            key: key.clone(),
            live_path: None,
            rule: None,
        },
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::DAEMON;
    use crate::test_util::{anchor, recv_within, session, store};
    use crate::threads::NewThread;
    use clax_core::publish::INDEX;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-png-body";
    const ORIGIN: &str = "http://localhost:5173";

    fn key(path: &str) -> PageKey {
        PageKey {
            origin: ORIGIN.into(),
            path: path.into(),
        }
    }

    fn page(st: &Store, path: &str, html: &str) -> ArtifactId {
        let e = st
            .ensure_live_page(DAEMON, &key(path), path, Some(html.as_bytes()))
            .unwrap();
        ArtifactId::parse(&e.artifact.id).unwrap()
    }

    fn new_thread(st: &Store, id: &ArtifactId, route: Option<&str>) -> NewThread {
        let a = st.get_artifact(id).unwrap().unwrap();
        let mut an = anchor();
        an.route = route.map(str::to_string);
        NewThread {
            version_n: a.current_version,
            anchor: an,
            author_name: "Ana".into(),
            author_public_id: None,
            body: "Fix this".into(),
            clip: Some(PNG.to_vec()),
            via_page: false,
        }
    }

    fn thread(st: &Store, id: &ArtifactId, route: Option<&str>) -> Thread {
        st.create_thread(DAEMON, id, new_thread(st, id, route))
            .unwrap()
    }

    fn index(st: &Store, id: &ArtifactId, n: u32) -> String {
        String::from_utf8(crate::test_util::content_file(st, id, n, INDEX).unwrap()).unwrap()
    }

    fn to(id: &ArtifactId, tid: &str) -> (String, Refile) {
        (
            id.to_string(),
            Refile {
                thread_id: tid.into(),
                live_path: None,
                route: None,
            },
        )
    }

    fn by(kind: &'static str) -> MoveBy {
        MoveBy {
            by: "viewer:u_x".into(),
            kind,
            rule_id: None,
        }
    }

    fn rule(st: &Store, pattern: &str) -> LiveRule {
        st.add_live_rule(DAEMON, ORIGIN, &PathPattern::parse(pattern).unwrap())
            .unwrap()
            .0
    }

    fn watchers(st: &Store, id: &ArtifactId) -> Vec<String> {
        let mut w: Vec<String> = st
            .watchers(id)
            .unwrap()
            .into_iter()
            .map(|w| w.session_id)
            .collect();
        w.sort();
        w
    }

    #[test]
    fn a_moved_thread_takes_its_snapshots_links_address_clip_and_agents() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a1");
        let b = page(&st, "/b", "<p>b1");
        let watcher = session(&st, "claude", "w");
        let target = session(&st, "claude", "t");
        st.watch(DAEMON, &watcher, &a, true).unwrap();
        let t = thread(&st, &a, Some("?x=1"));
        // An address linked to a later snapshot of /a, and one pending.
        st.mark_pending(&a, &t.id, "explicit", "claude").unwrap();
        st.ensure_live_page_linking(
            DAEMON,
            &key("/a"),
            "/a",
            Some(b"<p>a2"),
            std::slice::from_ref(&t.id),
            &[],
        )
        .unwrap();
        st.mark_pending(&a, &t.id, "explicit", "claude").unwrap();
        st.with_write(|c| {
            c.execute(
                "UPDATE threads SET target_session_id = ?2 WHERE id = ?1",
                params![t.id, target],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(crate::test_util::content_clip(&st, &a, &t.id).unwrap(), PNG);
        let before = st
            .events_after(0, 1000)
            .unwrap()
            .last()
            .map_or(0, |e| e.seq);

        let done = st
            .refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert_eq!(
            done.moved,
            vec![Moved {
                thread_id: t.id.clone(),
                from: a.to_string(),
                to: b.to_string()
            }]
        );
        // /a's version 1 (the thread's) and 2 (its address), then /b's own
        // version 1 again, keeping its note.
        let ns: Vec<(u32, Option<String>)> = done
            .versions
            .iter()
            .map(|v| (v.n, v.note.clone()))
            .collect();
        assert_eq!(
            ns,
            vec![
                (2, Some(MOVED_NOTE.into())),
                (3, Some(MOVED_NOTE.into())),
                (4, Some("snapshot".into()))
            ]
        );
        assert_eq!(index(&st, &b, 2), "<p>a1");
        assert_eq!(index(&st, &b, 3), "<p>a2");
        assert_eq!(index(&st, &b, 4), "<p>b1");
        // A copy has its source's files, so its content hash.
        let hash = |id: &ArtifactId, n: u32| st.get_version(id, n).unwrap().unwrap().content_sha256;
        for (n, src) in [(2, (&a, 1)), (3, (&a, 2)), (4, (&b, 1))] {
            assert!(hash(&b, n).is_some());
            assert_eq!(hash(&b, n), hash(src.0, src.1), "version {n}");
        }
        assert_eq!(
            done.versions
                .iter()
                .map(|v| v.content_sha256.clone())
                .collect::<Vec<_>>(),
            [hash(&b, 2), hash(&b, 3), hash(&b, 4)]
        );
        assert_eq!(st.get_artifact(&b).unwrap().unwrap().current_version, 4);
        // Each copy is recorded as a snapshot of /b naming its source and
        // the source's addresses.
        let copies: Vec<(Option<String>, serde_json::Value)> = st
            .events_after(before, 100)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "live.snapshot")
            .map(|e| (e.ids.artifact2, serde_json::from_str(&e.body).unwrap()))
            .collect();
        let seen: Vec<_> = copies
            .iter()
            .map(|(src, b)| {
                (
                    b["n"].clone(),
                    src.clone(),
                    b["source"].clone(),
                    b["addresses"].clone(),
                    b["path"].clone(),
                )
            })
            .collect();
        let src = |id: &ArtifactId, n: u32| serde_json::json!({"artifact_id": id.as_str(), "n": n});
        assert_eq!(
            seen,
            vec![
                (
                    2.into(),
                    Some(a.to_string()),
                    src(&a, 1),
                    serde_json::json!([]),
                    "/b".into()
                ),
                (
                    3.into(),
                    Some(a.to_string()),
                    src(&a, 2),
                    serde_json::json!([t.id]),
                    "/b".into()
                ),
                (
                    4.into(),
                    Some(b.to_string()),
                    src(&b, 1),
                    serde_json::json!([]),
                    "/b".into()
                ),
            ]
        );
        let moved = st.get_thread(&t.id).unwrap().unwrap();
        assert_eq!(moved.artifact_id, b.as_str());
        assert_eq!(moved.version_n, 2);
        assert_eq!(moved.anchor.route, None);
        assert_eq!(moved.comments, t.comments);
        let x = st
            .thread_extras(std::slice::from_ref(&moved), false)
            .unwrap();
        assert_eq!(x[0].addressed_in, vec![3]);
        assert!(x[0].addressed_pending.is_some());
        assert!(st.has_pending(&b).unwrap() && !st.has_pending(&a).unwrap());
        let m = &x[0].moves[0];
        assert_eq!(
            (m.from_url.as_str(), m.to_url.as_str(), m.kind.as_str()),
            (
                "http://localhost:5173/a?x=1",
                "http://localhost:5173/b",
                "move"
            )
        );
        assert_eq!(crate::test_util::content_clip(&st, &a, &t.id), None);
        assert_eq!(crate::test_util::content_clip(&st, &b, &t.id).unwrap(), PNG);
        assert_eq!(st.read_clip(&b, &t.id).unwrap().unwrap(), PNG);
        let mut want = vec![watcher.clone(), target.clone()];
        want.sort();
        assert_eq!(watchers(&st, &b), want, "its agents follow it");

        // Moving it again to where it is changes nothing.
        let again = st
            .refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert!(again.moved.is_empty() && again.versions.is_empty());
        // Deleting the page it left keeps it whole.
        st.delete_artifact(DAEMON, &a).unwrap();
        let kept = st.get_thread(&t.id).unwrap().unwrap();
        let x = st
            .thread_extras(std::slice::from_ref(&kept), false)
            .unwrap();
        assert_eq!((x[0].moves.len(), x[0].addressed_in.clone()), (1, vec![3]));
        assert_eq!(index(&st, &b, 2), "<p>a1");
        st.delete_thread(DAEMON, &t.id).unwrap();
    }

    #[test]
    fn a_moved_legacy_version_is_hashed_with_its_files() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a1");
        let b = page(&st, "/b", "<p>b1");
        let t = thread(&st, &a, None);
        // /a's version 1 as written before content hashes.
        st.with_write(|c| {
            let json: String = c.query_row(
                "SELECT files_json FROM versions WHERE artifact_id = ?1 AND n = 1",
                params![a.as_str()],
                |r| r.get(0),
            )?;
            let mut files: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&json).unwrap();
            for meta in files.values_mut() {
                meta.as_object_mut().unwrap().remove("sha256");
            }
            c.execute(
                "UPDATE versions SET files_json = ?2, content_sha256 = NULL
                 WHERE artifact_id = ?1 AND n = 1",
                params![a.as_str(), serde_json::Value::Object(files).to_string()],
            )?;
            Ok(())
        })
        .unwrap();
        let legacy = st.get_version(&a, 1).unwrap().unwrap();
        assert!(legacy.content_sha256.is_none());
        assert!(legacy.files.values().all(|f| f.sha256.is_none()));

        st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        // The copy records its files' hashes along with its content hash.
        let copy = st.get_version(&b, 2).unwrap().unwrap();
        assert_eq!(copy.note.as_deref(), Some(MOVED_NOTE));
        assert_eq!(
            copy.files["index.html"].sha256.as_deref(),
            Some(clax_core::audit::sha256_hex(b"<p>a1").as_str())
        );
        assert!(copy.content_sha256.is_some());
        assert_eq!(
            copy.content_sha256,
            clax_core::audit::content_manifest_sha256(&copy.files)
        );
    }

    #[test]
    fn a_version_copied_onto_a_page_records_the_pages_declaration() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let caps = serde_json::json!({"db": {}});
        st.with_write(|c| {
            c.execute(
                "UPDATE artifacts SET capabilities_json = ?2 WHERE id = ?1",
                params![b.as_str(), caps.to_string()],
            )?;
            Ok(())
        })
        .unwrap();
        let t = thread(&st, &a, None);
        st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        // /b's version 2 is the copy of /a's version 1.
        assert_eq!(st.get_thread(&t.id).unwrap().unwrap().version_n, 2);
        let raw: Option<String> = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT capabilities_json FROM versions WHERE artifact_id = ?1 AND n = 2",
                    params![b.as_str()],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(raw.as_deref(), Some(caps.to_string().as_str()));
    }

    #[test]
    fn a_move_reuses_versions_the_page_already_holds() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let t = thread(&st, &a, None);
        let there = st
            .refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert_eq!(there.versions.len(), 2, "a copy, and /b's own on top");
        // Back to /a: its version 1 has the same bytes; nothing is written.
        let back = st
            .refile_threads(DAEMON, &[to(&a, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert!(back.versions.is_empty());
        assert_eq!(st.get_thread(&t.id).unwrap().unwrap().version_n, 1);
        assert_eq!(st.get_artifact(&a).unwrap().unwrap().current_version, 1);
        // And to /b again: its copy is reused, and its current version
        // stays.
        let again = st
            .refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert!(again.versions.is_empty());
        assert_eq!(st.get_thread(&t.id).unwrap().unwrap().version_n, 2);
        assert_eq!(st.get_artifact(&b).unwrap().unwrap().current_version, 3);
    }

    #[test]
    fn a_failed_refiling_writes_nothing() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let c = page(&st, "/c", "<p>c");
        let b = page(&st, "/b", "<p>b");
        let t1 = thread(&st, &a, None);
        let t2 = thread(&st, &c, None);
        // /c's snapshot is gone from the content store: its link fails mid-way.
        clax_core::content::wait(st.content().remove_version(&c, 1)).unwrap();
        let err = st.refile_threads(
            DAEMON,
            &[to(&b, &t1.id), to(&b, &t2.id)],
            &by(KIND_MOVE),
            &[],
        );
        assert!(err.is_err());
        assert_eq!(st.get_artifact(&b).unwrap().unwrap().current_version, 1);
        assert_eq!(st.list_versions(&b).unwrap().len(), 1);
        for n in 2..=4 {
            assert!(
                !crate::test_util::content_version_exists(&st, &b, n),
                "no version {n} left behind"
            );
        }
        assert_eq!(
            st.get_thread(&t1.id).unwrap().unwrap().artifact_id,
            a.as_str()
        );
    }

    #[test]
    fn a_thread_moves_only_within_its_origin_and_only_from_a_live_page() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let t = thread(&st, &a, None);
        let other = st
            .ensure_live_page(
                DAEMON,
                &PageKey {
                    origin: "http://localhost:3000".into(),
                    path: "/".into(),
                },
                "o",
                None,
            )
            .unwrap();
        let other = ArtifactId::parse(&other.artifact.id).unwrap();
        let err = st
            .refile_threads(DAEMON, &[to(&other, &t.id)], &by(KIND_MOVE), &[])
            .unwrap_err();
        assert!(matches!(err, CoreError::Invalid { code, .. } if code == "cross_origin"));
        let html = crate::test_util::artifact(&st, None);
        let h = st
            .create_thread(
                DAEMON,
                &html,
                NewThread {
                    version_n: 1,
                    anchor: anchor(),
                    author_name: "Ana".into(),
                    author_public_id: None,
                    body: "x".into(),
                    clip: None,
                    via_page: false,
                },
            )
            .unwrap();
        let err = st
            .refile_threads(DAEMON, &[to(&a, &h.id)], &by(KIND_MOVE), &[])
            .unwrap_err();
        assert!(matches!(err, CoreError::Invalid { code, .. } if code == "not_live"));
        assert!(matches!(
            st.refile_threads(DAEMON, &[to(&a, "nope")], &by(KIND_MOVE), &[]),
            Err(CoreError::NotFound)
        ));
        assert_eq!(st.get_artifact(&other).unwrap().unwrap().current_version, 1);
    }

    #[test]
    fn a_thread_made_at_a_mapped_path_starts_the_scope_watches_covering_it() {
        let (_d, st) = store();
        let sid = session(&st, "claude", "s");
        rule(&st, "/users/:id");
        let canon = page(&st, "/users/:id", "<p>c");
        st.live_watch(DAEMON, &sid, &key("/users/3"), true).unwrap();
        let seq = st.newest_seq().unwrap();
        st.create_live_thread(
            DAEMON,
            &canon,
            new_thread(&st, &canon, None),
            None,
            Some("/users/3"),
        )
        .unwrap()
        .unwrap();
        let ev = st.events_after(seq, 10).unwrap();
        let kinds: Vec<&str> = ev.iter().map(|e| e.kind.as_str()).collect();
        // The thread, then the watch it brought about.
        assert_eq!(kinds, ["thread.open", "comment.add", "watch.start"]);
        let body: serde_json::Value = serde_json::from_str(&ev[2].body).unwrap();
        assert_eq!(
            (
                &body["target"],
                &body["source"],
                &body["cause"],
                &body["path"]
            ),
            (
                &serde_json::json!("page"),
                &serde_json::json!("scope"),
                &serde_json::json!("scope"),
                &serde_json::json!("/users/:id")
            )
        );
        assert_eq!(ev[2].ids.session.as_deref(), Some(sid.as_str()));
        assert_eq!(ev[2].ids.artifact.as_deref(), Some(canon.as_str()));
    }

    #[test]
    fn rules_map_lookups_merge_in_batches_and_unmerge() {
        let (_d, st) = store();
        let one = page(&st, "/users/1", "<p>1");
        let two = page(&st, "/users/2", "<p>2");
        let t1 = thread(&st, &one, None);
        let t2 = thread(&st, &two, Some("#/tab"));
        let all = rule(&st, "/users/*");
        let r = st.resolve_live_key(&key("/users/9/x")).unwrap();
        assert_eq!(
            (r.key, r.live_path.as_deref()),
            (key("/users/*"), Some("/users/9/x"))
        );
        assert_eq!(r.rule.as_ref(), Some(&all));
        // A more specific rule does not capture another rule's own path.
        let id = rule(&st, "/users/:id");
        assert_eq!(
            st.resolve_live_key(&key("/users/*")).unwrap().rule,
            Some(all.clone())
        );
        assert_eq!(
            st.resolve_live_key(&key("/users/3")).unwrap().rule,
            Some(id.clone())
        );

        let (batch, remaining) = st.merge_candidates(&id, 1).unwrap();
        assert_eq!((batch.len(), remaining), (1, 1));
        assert_eq!(batch[0].thread_id, t1.id);
        assert_eq!(batch[0].live_path.as_deref(), Some("/users/1"));
        let canon = st
            .ensure_live_page(DAEMON, &key("/users/:id"), "U", None)
            .unwrap();
        let canon_id = ArtifactId::parse(&canon.artifact.id).unwrap();
        let merge = MoveBy {
            by: "viewer:u_x".into(),
            kind: KIND_MERGE,
            rule_id: Some(id.id.clone()),
        };
        let moves = |b: Vec<Refile>| -> Vec<(String, Refile)> {
            b.into_iter().map(|r| (canon_id.to_string(), r)).collect()
        };
        let fresh = [canon_id.to_string()];
        st.refile_threads(DAEMON, &moves(batch), &merge, &fresh)
            .unwrap();
        let (batch, remaining) = st.merge_candidates(&id, 1).unwrap();
        assert_eq!((batch.len(), remaining), (1, 0));
        assert_eq!(batch[0].route.as_deref(), Some("#/tab"));
        st.refile_threads(DAEMON, &moves(batch), &merge, &fresh)
            .unwrap();
        assert!(st.merge_candidates(&id, 1).unwrap().0.is_empty());
        // The placeholder of the page made for the merge stays below.
        let v = st.list_versions(&canon_id).unwrap();
        assert!(
            v.iter()
                .skip(1)
                .all(|v| v.note.as_deref() == Some(MOVED_NOTE))
        );

        // Deleting the rule: lookups stop mapping, then the threads go back.
        let gone = st.mark_rule_deleted(DAEMON, &id.id).unwrap().unwrap();
        assert!(gone.deleting);
        assert_eq!(
            st.resolve_live_key(&key("/users/3")).unwrap().rule,
            Some(all.clone())
        );
        let (back, remaining) = st.unmerge_candidates(&gone, 10).unwrap();
        assert_eq!(remaining, 0);
        let mut targets: Vec<String> = back.iter().map(|(k, _)| k.path.clone()).collect();
        targets.sort();
        // `/users/*` still maps them: they go to its canonical page.
        assert_eq!(targets, vec!["/users/*", "/users/*"]);
        st.drop_rule(DAEMON, &id.id).unwrap();
        assert_eq!(st.live_rule(&id.id).unwrap(), None);
        // Without any rule, a thread goes back to its own path's page.
        st.mark_rule_deleted(DAEMON, &all.id).unwrap();
        let (back, _) = st.unmerge_candidates(&all, 10).unwrap();
        assert!(back.is_empty(), "/users/* merged nothing itself");
        let (back, _) = st.unmerge_candidates(&gone, 10).unwrap();
        let mut targets: Vec<String> = back.iter().map(|(k, _)| k.path.clone()).collect();
        targets.sort();
        assert_eq!(targets, vec!["/users/1", "/users/2"]);
        let unmerge = MoveBy {
            by: "viewer:u_x".into(),
            kind: KIND_UNMERGE,
            rule_id: Some(id.id.clone()),
        };
        let moves: Vec<(String, Refile)> = back
            .into_iter()
            .map(|(k, r)| (st.find_live_page(&k).unwrap().unwrap().artifact_id, r))
            .collect();
        st.refile_threads(DAEMON, &moves, &unmerge, &[]).unwrap();
        assert_eq!(
            st.get_thread(&t1.id).unwrap().unwrap().artifact_id,
            one.as_str()
        );
        let x = st
            .thread_extras(&[st.get_thread(&t2.id).unwrap().unwrap()], false)
            .unwrap();
        assert_eq!(x[0].live_path, None);
        assert_eq!(x[0].moves.last().unwrap().kind, KIND_UNMERGE);
        assert!(st.unmerge_candidates(&gone, 10).unwrap().0.is_empty());
        // Adding a deleted rule again puts it back in force.
        let (again, new) = st
            .add_live_rule(DAEMON, ORIGIN, &PathPattern::parse("/users/*").unwrap())
            .unwrap();
        assert!(!new && !again.deleting && again.id == all.id);
    }

    #[test]
    fn scope_watches_cover_a_merged_page_by_its_threads_paths() {
        let (_d, st) = store();
        let one = session(&st, "claude", "one");
        let two = session(&st, "claude", "two");
        st.live_watch(DAEMON, &one, &key("/users/1"), true).unwrap();
        let canon = st
            .ensure_live_page(DAEMON, &key("/users/:id"), "U", None)
            .unwrap();
        let canon = ArtifactId::parse(&canon.artifact.id).unwrap();
        assert!(watchers(&st, &canon).is_empty());
        let made = st
            .create_live_thread(
                DAEMON,
                &canon,
                new_thread(&st, &canon, None),
                None,
                Some("/users/1"),
            )
            .unwrap()
            .unwrap();
        let open = st
            .events_after(0, 1000)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "thread.open" && e.ids.thread.as_deref() == Some(made.id.as_str()))
            .unwrap();
        let body: serde_json::Value = serde_json::from_str(&open.body).unwrap();
        assert_eq!(body["live_path"], "/users/1", "the path the rule mapped");
        assert_eq!(watchers(&st, &canon), vec![one.clone()]);
        // A scope made later covers it by the same path; removing it too.
        let (_, covered) = st.live_watch(DAEMON, &two, &key("/users/1"), true).unwrap();
        assert_eq!(covered, vec![canon.to_string()]);
        assert_eq!(
            st.live_unwatch(DAEMON, &two, &key("/users/1")).unwrap(),
            vec![canon.to_string()]
        );
        assert_eq!(watchers(&st, &canon), vec![one]);
        // Pending addresses settle only for threads made at the path.
        let ids: Vec<String> = st
            .list_threads(&canon, true, None, 10)
            .unwrap()
            .0
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(st.pending_at_path(&ids, ORIGIN, "/users/1").unwrap(), ids);
        assert!(
            st.pending_at_path(&ids, ORIGIN, "/users/2")
                .unwrap()
                .is_empty()
        );
        assert!(
            st.pending_at_path(&ids, "http://x", "/users/1")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_deleted_rule_put_back_in_force_is_not_dropped() {
        let (_d, st) = store();
        let r = rule(&st, "/users/:id");
        st.mark_rule_deleted(DAEMON, &r.id).unwrap();
        // A re-add lands between the un-merge and the drop.
        let (back, new) = st
            .add_live_rule(DAEMON, ORIGIN, &PathPattern::parse("/users/:id").unwrap())
            .unwrap();
        assert!(!new && !back.deleting);
        assert!(!st.drop_rule(DAEMON, &r.id).unwrap());
        assert_eq!(st.live_rules(ORIGIN).unwrap(), vec![back]);
        st.mark_rule_deleted(DAEMON, &r.id).unwrap();
        assert!(st.drop_rule(DAEMON, &r.id).unwrap());
        assert_eq!(st.live_rule(&r.id).unwrap(), None);
    }

    #[test]
    fn what_a_page_showed_stays_current_after_a_move_onto_it() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let c = page(&st, "/c", "<p>c");
        let made = st.ensure_live_page(DAEMON, &key("/b"), "/b", None).unwrap();
        let b = ArtifactId::parse(&made.artifact.id).unwrap();
        let t1 = thread(&st, &a, None);
        let t2 = thread(&st, &c, None);
        st.refile_threads(DAEMON, &[to(&b, &t1.id)], &by(KIND_MOVE), &[b.to_string()])
            .unwrap();
        // /b: v1 its placeholder, v2 /a's snapshot, current.
        assert_eq!(st.get_artifact(&b).unwrap().unwrap().current_version, 2);
        st.refile_threads(DAEMON, &[to(&b, &t2.id)], &by(KIND_MOVE), &[])
            .unwrap();
        let cur = st.get_artifact(&b).unwrap().unwrap().current_version;
        assert_eq!(cur, 4);
        assert_eq!(index(&st, &b, 3), "<p>c");
        assert_eq!(index(&st, &b, cur), "<p>a", "not the placeholder");
    }

    #[test]
    fn a_moved_threads_inbox_items_follow_it() {
        let (_d, st) = store();
        let sid = session(&st, "claude", "h1");
        let owner = st.owner_viewer(true).unwrap();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let t = st
            .create_thread(
                &clax_core::audit::AuditCtx::DAEMON,
                &a,
                NewThread {
                    author_public_id: Some(owner.public_id),
                    ..new_thread(&st, &a, None)
                },
            )
            .unwrap();
        st.add_comment(
            &clax_core::audit::AuditCtx::DAEMON,
            &t.id,
            crate::threads::NewComment {
                author_kind: crate::threads::AUTHOR_AGENT,
                author_name: "claude".into(),
                author_public_id: None,
                via_session_id: Some(sid),
                body: "done".into(),
                via_page: false,
            },
        )
        .unwrap();
        st.refile_threads(
            &clax_core::audit::AuditCtx::DAEMON,
            &[to(&b, &t.id)],
            &by(KIND_MOVE),
            &[],
        )
        .unwrap();
        let q = |aid: &ArtifactId| crate::inbox::InboxQuery {
            artifact: Some(aid.to_string()),
            ..Default::default()
        };
        assert_eq!(st.inbox_list(&q(&b)).unwrap().0.len(), 1);
        assert!(st.inbox_list(&q(&a)).unwrap().0.is_empty());
    }

    #[test]
    fn a_moved_threads_questions_and_last_delivery_follow_it() {
        let (_d, st) = store();
        let sid = session(&st, "claude", "h1");
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let t = thread(&st, &a, None);
        let qs = serde_json::from_value(serde_json::json!([{"question": "Which?",
            "header": "Pick", "options": [{"label": "A"}, {"label": "B"}]}]))
        .unwrap();
        let (q, _) = st
            .create_question(
                DAEMON,
                crate::questions::NewQuestion {
                    session_id: sid.clone(),
                    artifact_id: Some(a.to_string()),
                    source: crate::questions::Source::Ask,
                    tool_use_id: None,
                    questions: qs,
                    thread_id: Some(t.id.clone()),
                    in_terminal: false,
                    released: false,
                },
            )
            .unwrap();
        st.note_delivery(&sid, a.as_str(), Some(&t.id), None)
            .unwrap();
        st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert_eq!(
            st.question(&q.id).unwrap().unwrap().artifact_id.as_deref(),
            Some(b.as_str())
        );
        let s = st.session_signals(&sid).unwrap().unwrap();
        assert_eq!(
            (
                s.delivered_artifact_id.as_deref(),
                s.delivered_thread_id.as_deref()
            ),
            (Some(b.as_str()), Some(t.id.as_str()))
        );
    }

    #[test]
    fn a_moved_threads_approval_requests_follow_it() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let t = thread(&st, &a, None);
        let (sam, mia) = ("u_0000000000000000000000sam", "u_0000000000000000000000mia");
        st.with_write(|c| {
            c.execute(
                "INSERT INTO approval_requests (id, approver, author, artifact_id, thread_id, cause,
                    status, created_at, updated_at, decided_at)
                 VALUES ('r1', ?1, ?2, ?3, ?4, 'routing', 'declined', '2026-01-01T00:00:00.000Z',
                    '2026-01-01T00:00:01.000Z', '2026-01-01T00:00:01.000Z')",
                params![sam, mia, a.as_str(), t.id],
            )?;
            Ok(())
        })
        .unwrap();
        let state = |aid: &ArtifactId| {
            st.request_state(Some(sam), aid.as_str(), &t.id, &[mia.to_string()])
                .unwrap()
        };
        assert_eq!(
            state(&a),
            clax_core::visibility::placeholder::ApprovalState::Declined
        );
        st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert_eq!(
            state(&b),
            clax_core::visibility::placeholder::ApprovalState::Declined
        );
        assert_eq!(
            state(&a),
            clax_core::visibility::placeholder::ApprovalState::None
        );
    }

    #[test]
    fn staging_holds_no_writer() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let t = thread(&st, &a, None);
        let other = thread(&st, &b, None);
        let (staged_tx, staged_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        set_staged_hook(
            &st,
            Some(std::sync::Arc::new(move || {
                staged_tx.send(()).unwrap();
                recv_within("the go to finish the move", &go_rx.lock().unwrap());
            })),
        );
        std::thread::scope(|s| {
            let mover =
                s.spawn(|| st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[]));
            recv_within("the move's staging", &staged_rx);
            // The copies are staged and the move waits: a comment is
            // written meanwhile.
            st.add_comment(
                DAEMON,
                &other.id,
                crate::threads::NewComment {
                    author_kind: crate::threads::AUTHOR_VIEWER,
                    author_name: "Ana".into(),
                    author_public_id: None,
                    via_session_id: None,
                    body: "meanwhile".into(),
                    via_page: false,
                },
            )
            .unwrap();
            go_tx.send(()).unwrap();
            mover.join().unwrap().unwrap();
        });
        set_staged_hook(&st, None);
        assert_eq!(
            st.get_thread(&t.id).unwrap().unwrap().artifact_id,
            b.as_str()
        );
        assert_eq!(st.get_thread(&other.id).unwrap().unwrap().comments.len(), 2);
    }

    #[test]
    fn a_snapshot_written_while_staging_makes_the_move_stage_again() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b1");
        let t = thread(&st, &a, None);
        let (staged_tx, staged_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        set_staged_hook(
            &st,
            Some(std::sync::Arc::new(move || {
                staged_tx.send(()).unwrap();
                recv_within("the go to finish the staging", &go_rx.lock().unwrap());
            })),
        );
        std::thread::scope(|s| {
            let mover =
                s.spawn(|| st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[]));
            recv_within("the move's first staging", &staged_rx);
            // A snapshot of /b lands after the first staging.
            st.ensure_live_page(DAEMON, &key("/b"), "/b", Some(b"<p>b2"))
                .unwrap();
            go_tx.send(()).unwrap();
            recv_within("the move's second staging", &staged_rx);
            go_tx.send(()).unwrap();
            mover.join().unwrap().unwrap();
        });
        set_staged_hook(&st, None);
        // Staged again: /b's newest snapshot is what stays current.
        let cur = st.get_artifact(&b).unwrap().unwrap().current_version;
        assert_eq!(cur, 4);
        assert_eq!(index(&st, &b, 3), "<p>a");
        assert_eq!(index(&st, &b, cur), "<p>b2");
    }

    #[test]
    fn staging_is_bounded_and_the_rest_deferred() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let c = page(&st, "/c", "<p>c");
        let b = page(&st, "/b", "<p>b");
        let t1 = thread(&st, &a, None);
        let t2 = thread(&st, &c, None);
        // Both snapshots count as more than half the budget.
        let big = MAX_STAGE_BYTES / 2 + 1;
        st.with_write(|db| {
            for id in [&a, &c] {
                db.execute(
                    "UPDATE versions SET files_json = ?2 WHERE artifact_id = ?1 AND n = 1",
                    params![
                        id.as_str(),
                        serde_json::json!({INDEX: {"content_type": "text/html", "size": big}})
                            .to_string()
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let done = st
            .refile_threads(
                DAEMON,
                &[to(&b, &t1.id), to(&b, &t2.id)],
                &by(KIND_MOVE),
                &[],
            )
            .unwrap();
        assert_eq!((done.moved.len(), done.deferred), (1, 1));
        assert_eq!(
            st.get_thread(&t2.id).unwrap().unwrap().artifact_id,
            c.as_str()
        );
    }

    #[test]
    fn a_scope_watch_carried_by_a_move_goes_with_its_scope() {
        let (_d, st) = store();
        let a = page(&st, "/a", "<p>a");
        let b = page(&st, "/b", "<p>b");
        let sid = session(&st, "claude", "s");
        st.live_watch(DAEMON, &sid, &key("/a"), true).unwrap();
        assert_eq!(watchers(&st, &a), vec![sid.clone()]);
        let t = thread(&st, &a, None);
        st.refile_threads(DAEMON, &[to(&b, &t.id)], &by(KIND_MOVE), &[])
            .unwrap();
        assert_eq!(watchers(&st, &b), vec![sid.clone()]);
        let mut removed = st.live_unwatch(DAEMON, &sid, &key("/a")).unwrap();
        removed.sort();
        let mut want = vec![a.to_string(), b.to_string()];
        want.sort();
        assert_eq!(removed, want);
        assert!(watchers(&st, &b).is_empty());
    }

    #[test]
    fn an_origin_holds_a_bounded_number_of_rules() {
        let (_d, st) = store();
        for i in 0..MAX_RULES {
            st.add_live_rule(
                DAEMON,
                "http://x",
                &PathPattern::parse(&format!("/r{i}/:id")).unwrap(),
            )
            .unwrap();
        }
        let err = st
            .add_live_rule(
                DAEMON,
                "http://x",
                &PathPattern::parse("/last/:id").unwrap(),
            )
            .unwrap_err();
        assert!(matches!(err, CoreError::Invalid { code, .. } if code == "too_many_rules"));
        st.add_live_rule(
            DAEMON,
            "http://y",
            &PathPattern::parse("/last/:id").unwrap(),
        )
        .unwrap();
    }
}
