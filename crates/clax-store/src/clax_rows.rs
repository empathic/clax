//! One artifact's site rows, copied from one store to another of the same
//! schema: what a store that serves that artifact's site host alone (its
//! own object, its own database) needs while the instance's store remains
//! the system of record and hands it a copy.
//!
//! - [`Store::export_clax`] reads, in one snapshot, the rows the site
//!   routes read for an artifact (its site, its page runtime's `artifact`
//!   and `whoami`, and the access check before them), by the table list
//!   [`CLAX_TABLES`]: each table's selection rule and how an import takes
//!   it in. That list is the one place to extend.
//! - [`Store::export_holder`] reads the rows that say whether a site
//!   session's holder may still read: their viewer row and, when their
//!   session is bound to a browser session, that session's row (its
//!   cookie's SHA-256 alone, never the cookie) ([`HOLDER_TABLES`]).
//! - [`Store::import_clax`] takes either in, in one transaction, replacing
//!   what the target holds for that artifact (or that browser session):
//!   importing the same rows twice equals importing them once, and a newer
//!   export replaces an older one. It never deletes an `artifacts` or a
//!   `viewers` row: the target's own rows (its site sessions, say) may
//!   name them.
//!
//! Rows cross an object boundary as JSON ([`ClaxRows`]): each table's
//! column names and its rows' values, as SQLite holds them. An import
//! takes only the tables of the two lists and only columns the target's
//! table has.

use super::Store;
use clax_core::{ArtifactId, CoreError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// How an import takes a table's rows in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// Insert each row, or update the row with the same `key` columns in
    /// place, never deleting one: a row the target's own tables may name
    /// (`artifacts`, which every artifact table references).
    Update(&'static [&'static str]),
    /// Insert each row, replacing any row it collides with on a key
    /// (`INSERT OR REPLACE`), never deleting another: rows the selection
    /// names by a join in the source alone (a viewer, a tag), which the
    /// target cannot select again.
    Put,
    /// Delete the target's rows of the selection (its `?1` the carrier's
    /// key), then insert the exported ones, replacing any row they collide
    /// with: the table holds exactly what the source held.
    Replace,
}

/// A table an export carries: its name, the rows it carries (an SQL
/// condition on the table's own columns, `?1` the artifact's ID, or for a
/// holder's tables the key [`Store::export_holder`] binds), how an import
/// takes them in, and why the site routes need them.
#[derive(Clone, Copy, Debug)]
pub struct ClaxTable {
    pub name: &'static str,
    pub rows: &'static str,
    pub take: Take,
    pub why: &'static str,
}

/// The tables [`Store::export_clax`] carries for an artifact, in the order
/// an import takes them in (parents first: every artifact table references
/// `artifacts`).
pub const CLAX_TABLES: &[ClaxTable] = &[
    ClaxTable {
        name: "artifacts",
        rows: "id = ?1 OR id = (SELECT draft_of FROM artifacts
                 WHERE id = ?1 AND hidden = 1 AND draft_inherit_net = 1)",
        take: Take::Update(&["id"]),
        why: "the artifact itself, deleted or not (get_artifact, site_open_to_world, \
              link_access, reach, analytics_on, content_security_policy, and with its \
              declaration and hidden flag site_policy); for a hidden \
              draft also its live app, whose content_security_policy it follows \
              (site_sessions.rs content_security_policy)",
    },
    ClaxTable {
        name: "viewers",
        rows: "owner = 1
            OR public_id = (SELECT person FROM artifacts WHERE id = ?1)
            OR id IN (SELECT viewer_id FROM artifact_shares WHERE artifact_id = ?1)
            OR public_id = (SELECT starter FROM briefs WHERE artifact_id = ?1)",
        take: Take::Put,
        why: "the instance's owner (owner_viewer, owner_public_id: whoami, the owner's \
              scope), the artifact's maker (whether they are revoked: reach, link_access, \
              site_open_to_world), each share's viewer (share_rights, person_rights) and \
              its brief's starter (brief_starters)",
    },
    ClaxTable {
        name: "tags",
        rows: "id IN (SELECT tag_id FROM artifact_tags WHERE artifact_id = ?1)",
        take: Take::Put,
        why: "the artifact's tags, which get_artifact reads with it",
    },
    ClaxTable {
        name: "versions",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "every version's files (file_meta, version_root, list_versions)",
    },
    ClaxTable {
        name: "assets",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "its assets (get_asset: /_clax/blob/<asset ID>)",
    },
    ClaxTable {
        name: "external_artifacts",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "whether it is external, which get_artifact reads as its kind",
    },
    ClaxTable {
        name: "artifact_tags",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "which tags it has (get_artifact)",
    },
    ClaxTable {
        name: "artifact_shares",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "who it is shared with (share_rights: holder_reads, whoami's can_edit)",
    },
    ClaxTable {
        name: "capability_approvals",
        rows: "artifact_id = ?1 OR artifact_id = (SELECT draft_of FROM artifacts
                 WHERE id = ?1 AND hidden = 1 AND draft_inherit_net = 1)",
        take: Take::Replace,
        why: "the current declaration (capabilities_in_force: /_clax/api/artifact; \
              site_policy: the framing of its content, its frame capability); a hidden \
              draft's is its live app's",
    },
    ClaxTable {
        name: "app_bundles",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "its app bundle (latest_app_bundle: /_clax/api/artifact's app fields)",
    },
    ClaxTable {
        name: "app_installs",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "its installs (install_count: /_clax/api/artifact's app fields)",
    },
    ClaxTable {
        name: "live_pages",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "a live page's origin and path (live_page_of: /_clax/api/artifact)",
    },
    ClaxTable {
        name: "live_merged_pages",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "a live page a join merged away, a live page still (live_origin: the site \
              hides it from who may not see live pages)",
    },
    ClaxTable {
        name: "app_data_moved",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "whether its documents moved to its own store (app_data_state: the page \
              runtime's docs routes)",
    },
    ClaxTable {
        name: "briefs",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "who started its brief (brief_starters: /_clax/api/artifact)",
    },
    ClaxTable {
        name: "quickstarts",
        rows: "artifact_id = ?1",
        take: Take::Replace,
        why: "whether it is a seeded quickstart (is_quickstart: a reel file the version \
              lacks)",
    },
];

/// The tables an artifact's first copy carries besides
/// ([`Store::export_site_sessions`]): the site sessions the instance's own
/// store made for it before a store of its own served its site, each by
/// the SHA-256 of its ID alone (never the ID), `?1` the artifact's ID and
/// `?2` now. They are taken in beside the target's own, which an import
/// never deletes.
pub const SESSION_TABLES: &[ClaxTable] = &[ClaxTable {
    name: "site_sessions",
    rows: "artifact_id = ?1 AND expires_at > ?2",
    take: Take::Put,
    why: "the sessions its site's visitors signed in with on the instance \
          (site_session_of_hash), so they stay signed in when its own store \
          serves the site",
}];

/// The tables [`Store::export_holder`] carries, `?1` its holder's public
/// ID (null for the owner, or no one) and `?2` the browser session's
/// cookie SHA-256 (null for none). `browser_sessions` is replaced by that
/// SHA-256, its key: a session the source no longer holds is gone from the
/// target too.
pub const HOLDER_TABLES: &[ClaxTable] = &[
    ClaxTable {
        name: "viewers",
        rows: "public_id = ?1
            OR id = (SELECT viewer_id FROM browser_sessions WHERE sha256 = ?2)",
        take: Take::Put,
        why: "the holder's viewer row (person_rights, viewer_by_public_id) and the \
              browser session's (browser_session_of_hash)",
    },
    ClaxTable {
        name: "browser_sessions",
        rows: "sha256 = ?1",
        take: Take::Replace,
        why: "the browser session a site session is bound to (bound_session_live)",
    },
];

/// One SQLite value as it crosses an object boundary: JSON `null`, an
/// integer, a real, a string, or a blob as an array of bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cell {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<rusqlite::types::Value> for Cell {
    fn from(v: rusqlite::types::Value) -> Cell {
        use rusqlite::types::Value as V;
        match v {
            V::Null => Cell::Null,
            V::Integer(i) => Cell::Integer(i),
            V::Real(r) => Cell::Real(r),
            V::Text(t) => Cell::Text(t),
            V::Blob(b) => Cell::Blob(b),
        }
    }
}

impl rusqlite::ToSql for Cell {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::{ToSqlOutput, ValueRef};
        Ok(ToSqlOutput::Borrowed(match self {
            Cell::Null => ValueRef::Null,
            Cell::Integer(i) => ValueRef::Integer(*i),
            Cell::Real(r) => ValueRef::Real(*r),
            Cell::Text(t) => ValueRef::Text(t.as_bytes()),
            Cell::Blob(b) => ValueRef::Blob(b),
        }))
    }
}

/// One table's rows: its name, the key its selection was made by (`?1`
/// of its rule: the artifact's ID, or the browser session's SHA-256), its
/// columns, and each row's values in that order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableRows {
    pub table: String,
    pub key: Option<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// An export ([`Store::export_clax`], [`Store::export_holder`]), for
/// [`Store::import_clax`]: every table of its list, rows or none, in the
/// order they are taken in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaxRows {
    pub tables: Vec<TableRows>,
}

/// The rows of `t` that its rule selects on `c` with `binds`, in a stable
/// order (by their values), with the table's column names.
fn select(
    c: &Connection,
    t: &ClaxTable,
    key: Option<&str>,
    binds: &[&dyn rusqlite::ToSql],
) -> Result<TableRows> {
    let mut stmt = c.prepare(&format!("SELECT * FROM \"{}\" WHERE {}", t.name, t.rows))?;
    let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let n = columns.len();
    let mut rows: Vec<Vec<Cell>> = stmt
        .query_map(binds, |r| {
            (0..n)
                .map(|i| r.get::<_, rusqlite::types::Value>(i).map(Cell::from))
                .collect()
        })?
        .collect::<rusqlite::Result<_>>()?;
    rows.sort_by_cached_key(|r| serde_json::to_string(r).unwrap_or_default());
    Ok(TableRows {
        table: t.name.to_string(),
        key: key.map(str::to_string),
        columns,
        rows,
    })
}

/// The spec of table `name` in either list, the artifact's first (a table
/// in both is taken in the same way: the lists' test checks it).
fn spec_of(name: &str) -> Option<&'static ClaxTable> {
    CLAX_TABLES
        .iter()
        .chain(HOLDER_TABLES)
        .chain(SESSION_TABLES)
        .find(|t| t.name == name)
}

/// Refused rows: `invalid` with code `clax_rows`.
fn refused(msg: String) -> CoreError {
    CoreError::invalid("clax_rows", msg)
}

/// Takes `rows` of one table in on `tx` ([`Take`]).
fn take_in(tx: &rusqlite::Transaction<'_>, rows: &TableRows) -> Result<()> {
    let spec = spec_of(&rows.table)
        .ok_or_else(|| refused(format!("'{}' is not a table an export carries", rows.table)))?;
    let known: Vec<String> = tx
        .prepare_cached("SELECT name FROM pragma_table_info(?1)")?
        .query_map(params![spec.name], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(c) = rows.columns.iter().find(|c| !known.contains(c)) {
        return Err(refused(format!("'{}' has no column '{c}'", spec.name)));
    }
    if rows.rows.iter().any(|r| r.len() != rows.columns.len()) {
        return Err(refused(format!(
            "a row of '{}' has the wrong width",
            spec.name
        )));
    }
    let cols = rows
        .columns
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let marks = (1..=rows.columns.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert = match spec.take {
        Take::Update(key) => {
            let set = rows
                .columns
                .iter()
                .filter(|c| !key.contains(&c.as_str()))
                .map(|c| format!("\"{c}\" = excluded.\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let key = key
                .iter()
                .map(|k| format!("\"{k}\""))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "INSERT INTO \"{}\" ({cols}) VALUES ({marks}) ON CONFLICT ({key}) DO UPDATE SET {set}",
                spec.name
            )
        }
        Take::Put | Take::Replace => {
            format!(
                "INSERT OR REPLACE INTO \"{}\" ({cols}) VALUES ({marks})",
                spec.name
            )
        }
    };
    if spec.take == Take::Replace {
        let key = rows
            .key
            .as_deref()
            .ok_or_else(|| refused(format!("'{}' is replaced by a key it lacks", spec.name)))?;
        tx.execute(
            &format!("DELETE FROM \"{}\" WHERE {}", spec.name, spec.rows),
            params![key],
        )?;
    }
    let mut stmt = tx.prepare(&insert)?;
    for row in &rows.rows {
        stmt.execute(rusqlite::params_from_iter(row.iter()))?;
    }
    Ok(())
}

impl Store {
    /// Artifact `aid`'s rows the site routes read ([`CLAX_TABLES`]), read
    /// in one snapshot: its own row (deleted or not) and its versions,
    /// assets, shares, approval, app bundle, live page and brief, the
    /// viewers those name and the instance's owner, and for a hidden draft
    /// its live app's row and approval.
    ///
    /// # Errors
    /// `NotFound` when the store holds no row of `aid` (a purged
    /// artifact); the database's.
    pub fn export_clax(&self, aid: &ArtifactId) -> Result<ClaxRows> {
        self.with_read(|c| {
            let id = aid.as_str();
            let held: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1)",
                params![id],
                |r| r.get(0),
            )?;
            if !held {
                return Err(CoreError::NotFound);
            }
            let tables = CLAX_TABLES
                .iter()
                .map(|t| select(c, t, Some(id), &[&id]))
                .collect::<Result<_>>()?;
            Ok(ClaxRows { tables })
        })
    }

    /// Whether this store holds a row of artifact `aid` (deleted or not):
    /// in a store that serves one artifact's site, whether it took a copy.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_holds(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1)",
                params![aid.as_str()],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether this store holds a row of artifact `aid` that was deleted
    /// (a deleted artifact is never undeleted): one its own server is sent
    /// no copy of.
    ///
    /// # Errors
    /// The database's.
    pub fn clax_deleted(&self, aid: &ArtifactId) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM artifacts WHERE id = ?1 AND deleted_at IS NOT NULL)",
                params![aid.as_str()],
                |r| r.get(0),
            )?)
        })
    }

    /// Artifact `aid`'s site sessions that have not expired
    /// ([`SESSION_TABLES`]), and each one's holder with the browser session
    /// it is bound to (its cookie's SHA-256), once each, read in one
    /// snapshot.
    ///
    /// # Errors
    /// The database's.
    #[allow(clippy::type_complexity)]
    pub fn export_site_sessions(
        &self,
        aid: &ArtifactId,
    ) -> Result<(
        ClaxRows,
        Vec<(crate::site_sessions::Holder, Option<String>)>,
    )> {
        let now = self.now();
        self.with_read(|c| {
            let id = aid.as_str();
            let rows = select(c, &SESSION_TABLES[0], Some(id), &[&id, &now])?;
            let mut stmt = c.prepare(
                "SELECT DISTINCT holder_kind, holder, browser_session FROM site_sessions
                  WHERE artifact_id = ?1 AND expires_at > ?2
                  ORDER BY holder_kind, holder, browser_session",
            )?;
            let holders = stmt
                .query_map(params![id, now], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter_map(|(kind, who, browser)| {
                    crate::site_sessions::Holder::from_parts(&kind, who).map(|h| (h, browser))
                })
                .collect();
            Ok((ClaxRows { tables: vec![rows] }, holders))
        })
    }

    /// The rows that decide whether site session holder `holder` may still
    /// read ([`HOLDER_TABLES`]), read in one snapshot: their viewer row (the
    /// owner's for [`Holder::Owner`](crate::site_sessions::Holder::Owner),
    /// none for a link viewer), and when `browser_session_sha256` names the
    /// browser session the site session is bound to, that session's row
    /// (none when the source no longer holds it) and its viewer's row.
    ///
    /// # Errors
    /// The database's.
    pub fn export_holder(
        &self,
        holder: &crate::site_sessions::Holder,
        browser_session_sha256: Option<&str>,
    ) -> Result<ClaxRows> {
        use crate::site_sessions::Holder;
        self.with_read(|c| {
            let pid: Option<String> = match holder {
                Holder::Person(p) | Holder::Guest(p) => Some(p.clone()),
                Holder::Owner => c
                    .query_row("SELECT public_id FROM viewers WHERE owner = 1", [], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .flatten(),
                Holder::Link => None,
            };
            let [viewers, sessions] = HOLDER_TABLES else {
                unreachable!("two holder tables")
            };
            let mut tables = vec![select(c, viewers, None, &[&pid, &browser_session_sha256])?];
            if let Some(sha) = browser_session_sha256 {
                tables.push(select(c, sessions, Some(sha), &[&sha])?);
            }
            Ok(ClaxRows { tables })
        })
    }

    /// Takes `rows` (an export of a store of the same schema) in, in one
    /// transaction, each table as its list says ([`Take`]): what this store
    /// holds of the artifact (or the browser session) is replaced by them.
    /// A hidden draft among them is remembered as hidden, as one made here
    /// is. An import moves the visibility generation
    /// ([`Store::visibility_generation`]): the people and rights it carries
    /// may change what anyone here may see.
    ///
    /// # Errors
    /// `clax_rows` (invalid) for a table no list carries, a column the
    /// table lacks or a row of the wrong width, and nothing is taken in;
    /// the database's.
    pub fn import_clax(&self, rows: &ClaxRows) -> Result<()> {
        self.with_tx(|tx| {
            for t in &rows.tables {
                take_in(tx, t)?;
            }
            self.visibility_changed();
            Ok(())
        })?;
        for t in rows.tables.iter().filter(|t| t.table == "artifacts") {
            let (Some(id), Some(hidden)) = (
                t.columns.iter().position(|c| c == "id"),
                t.columns.iter().position(|c| c == "hidden"),
            ) else {
                continue;
            };
            for r in &t.rows {
                if let (Cell::Text(id), Cell::Integer(1)) = (&r[id], &r[hidden]) {
                    self.hidden.insert(id);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::identities::GitHubUser;
    use crate::shares::{ShareAccess, ShareTo};
    use crate::test_util::{DAEMON, artifact, store};
    use clax_core::publish::validate;

    /// A hosted store with the owner, person Mia (signed in), and an
    /// artifact of the owner's shared with her, with an asset: `(dir,
    /// store, mia, aid, share)`.
    fn source() -> (
        tempfile::TempDir,
        Store,
        crate::hosted::SignedIn,
        ArtifactId,
        String,
    ) {
        let (d, st) = store();
        st.hosted_setup(DAEMON, "Ada").unwrap();
        let user = GitHubUser {
            id: 7,
            login: "mia-k".into(),
            name: None,
            avatar_url: None,
        };
        let mia = crate::test_util::github_sign_in(&st, DAEMON, &user, false)
            .unwrap()
            .0;
        let aid = artifact(&st, None);
        st.add_asset(
            DAEMON,
            &aid,
            "text/plain",
            b"notes",
            &clax_core::attribution::Attribution::Owner,
        )
        .unwrap();
        let to = ShareTo::Person(mia.who.viewer.public_id.clone());
        let share = st
            .share_artifact(DAEMON, aid.as_str(), &to, ShareAccess::Viewer, None)
            .unwrap()
            .id;
        (d, st, mia, aid, share)
    }

    fn version(st: &Store, aid: &ArtifactId, n: u32) {
        let p = validate(
            serde_json::from_value(serde_json::json!({"contract": "clax@1.0", "if_version": n,
                "files": {"index.html": {"content": format!("<p>v{}</p>", n + 1), "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap()
        .by(clax_core::attribution::Attribution::Owner);
        st.publish_version(DAEMON, aid, p, None).unwrap();
    }

    /// What `st` holds of artifact `aid` for its site.
    fn rows(st: &Store, aid: &ArtifactId) -> ClaxRows {
        st.export_clax(aid).unwrap()
    }

    #[test]
    fn the_lists_take_each_table_one_way() {
        for t in CLAX_TABLES.iter().chain(HOLDER_TABLES) {
            let first = spec_of(t.name).unwrap();
            assert_eq!(first.take, t.take, "{}", t.name);
            if t.take == Take::Replace {
                let n = CLAX_TABLES
                    .iter()
                    .chain(HOLDER_TABLES)
                    .filter(|u| u.name == t.name)
                    .count();
                assert_eq!(n, 1, "{} is replaced by one rule alone", t.name);
            }
        }
    }

    #[test]
    fn a_deleted_artifact_is_held_and_deleted() {
        let (_a, a, _, aid, _) = source();
        let never = ArtifactId::parse("zzzzzzzzzzzz").unwrap();
        assert!(!a.clax_deleted(&aid).unwrap());
        assert!(!a.clax_deleted(&never).unwrap());
        a.delete_artifact(DAEMON, &aid).unwrap();
        assert!(a.clax_deleted(&aid).unwrap());
        assert!(a.clax_holds(&aid).unwrap(), "its row is kept");
    }

    #[test]
    fn rows_cross_as_json_and_import_twice_as_once() {
        let (_a, a, _, aid, _) = source();
        let (_b, b) = store();
        let there = rows(&a, &aid);
        let json = serde_json::to_string(&there).unwrap();
        let back: ClaxRows = serde_json::from_str(&json).unwrap();
        assert_eq!(back, there);
        b.import_clax(&back).unwrap();
        assert_eq!(rows(&b, &aid), there);
        b.import_clax(&back).unwrap();
        assert_eq!(rows(&b, &aid), there, "again, the same");
        assert_eq!(b.artifact_shares(aid.as_str()).unwrap().len(), 1);
        assert_eq!(b.list_assets(&aid).unwrap().len(), 1);
    }

    #[test]
    fn a_newer_export_replaces_the_older() {
        let (_a, a, mia, aid, share) = source();
        let (_b, b) = store();
        b.import_clax(&rows(&a, &aid)).unwrap();
        a.unshare_artifact(DAEMON, aid.as_str(), &share).unwrap();
        version(&a, &aid, 1);
        a.set_site_open_to_world(&aid, true).unwrap();
        b.import_clax(&rows(&a, &aid)).unwrap();
        assert_eq!(rows(&b, &aid), rows(&a, &aid));
        assert!(b.artifact_shares(aid.as_str()).unwrap().is_empty());
        assert_eq!(b.list_versions(&aid).unwrap().len(), 2);
        assert!(b.site_open_to_world(&aid).unwrap());
        // Mia's viewer row stays: a viewer row is never deleted.
        assert!(
            b.viewer_by_public_id(&mia.who.viewer.public_id)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn an_artifacts_import_leaves_anothers_rows_alone() {
        let (_a, a, mia, x, _) = source();
        let y = artifact(&a, None);
        let to = ShareTo::Person(mia.who.viewer.public_id);
        a.share_artifact(DAEMON, y.as_str(), &to, ShareAccess::Viewer, None)
            .unwrap();
        let (_b, b) = store();
        b.import_clax(&rows(&a, &x)).unwrap();
        b.import_clax(&rows(&a, &y)).unwrap();
        let ys = rows(&b, &y);
        version(&a, &x, 1);
        a.delete_artifact(DAEMON, &x).unwrap();
        b.import_clax(&rows(&a, &x)).unwrap();
        assert_eq!(rows(&b, &x), rows(&a, &x));
        assert!(
            b.get_artifact(&x).unwrap().is_none(),
            "deleted there, deleted here"
        );
        assert_eq!(rows(&b, &y), ys);
    }

    #[test]
    fn a_holders_browser_session_ends_here_as_it_ends_there() {
        let (_a, a, mia, aid, _) = source();
        let (_b, b) = store();
        b.import_clax(&rows(&a, &aid)).unwrap();
        let holder = crate::site_sessions::Holder::Person(mia.who.viewer.public_id.clone());
        let sha = mia.session.sha256_hex();
        b.import_clax(&a.export_holder(&holder, Some(&sha)).unwrap())
            .unwrap();
        assert_eq!(
            b.browser_session_of_hash(&sha)
                .unwrap()
                .map(|w| w.viewer.public_id),
            Some(mia.who.viewer.public_id.clone())
        );
        a.end_browser_session(DAEMON, mia.session.expose(), "sign_out")
            .unwrap();
        b.import_clax(&a.export_holder(&holder, Some(&sha)).unwrap())
            .unwrap();
        assert!(b.browser_session_of_hash(&sha).unwrap().is_none());
        // A session the source no longer holds is gone here too.
        a.with_tx(|tx| {
            tx.execute(
                "DELETE FROM browser_sessions WHERE sha256 = ?1",
                params![sha],
            )?;
            Ok(())
        })
        .unwrap();
        b.import_clax(&a.export_holder(&holder, Some(&sha)).unwrap())
            .unwrap();
        let held: bool = b
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM browser_sessions WHERE sha256 = ?1)",
                    params![sha],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(!held);
    }

    #[test]
    fn an_import_moves_the_visibility_generation() {
        let (_a, a, _, aid, _) = source();
        let (_b, b) = store();
        let before = b.visibility_generation();
        b.import_clax(&rows(&a, &aid)).unwrap();
        assert!(b.visibility_generation() > before);
    }

    #[test]
    fn a_code_made_in_one_store_redeems_in_the_store_that_keeps_it_alone() {
        let (_a, a, _, aid, _) = source();
        let (_b, b) = store();
        b.import_clax(&rows(&a, &aid)).unwrap();
        let holder = crate::site_sessions::Holder::Owner;
        let (code, row) = a.site_code_new(&aid, &holder, None, false, "st");
        b.site_code_put(&row).unwrap();
        assert!(
            a.site_code_redeem(&code, &aid, Some("st"))
                .unwrap()
                .is_none(),
            "the store that made it keeps no copy"
        );
        let (_, h, _) = b
            .site_code_redeem(&code, &aid, Some("st"))
            .unwrap()
            .unwrap();
        assert_eq!(h, holder);
        let json = serde_json::to_string(&row).unwrap();
        assert_eq!(
            serde_json::from_str::<crate::site_sessions::SiteCode>(&json).unwrap(),
            row
        );
    }

    #[test]
    fn an_import_takes_only_the_lists_tables_and_columns() {
        let (_b, b) = store();
        let bad = |table: &str, column: &str| ClaxRows {
            tables: vec![TableRows {
                table: table.into(),
                key: Some("x".into()),
                columns: vec![column.into()],
                rows: vec![vec![Cell::Text("x".into())]],
            }],
        };
        for (t, c) in [
            ("sessions", "id"),
            ("viewers", "id\" = 1; --"),
            ("viewers", "nope"),
        ] {
            let e = b.import_clax(&bad(t, c)).unwrap_err();
            assert!(matches!(e, CoreError::Invalid { .. }), "{t}.{c}: {e:?}");
        }
    }
}
