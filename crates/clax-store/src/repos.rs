//! [`SqliteHost`]: artifacts' git repositories in one SQLite database of
//! their own, the home's `repos.db`, as a clax-git [`RepoHost`]. The native
//! daemon keeps versions in it through `clax_content_git::GitContent`
//! ([`crate::native_content`]).
//!
//! The tables are the Worker's repository stand-in's
//! (`crates/clax-worker/src/repos/db.rs`), so a home and a `RepoDO` hold
//! repositories alike:
//!
//! - `git_repos(name)`: each repository;
//! - `git_objects(id, kind, data)`: every object, content-addressed, stored
//!   once and whole (a file carried through many versions, or shared by a
//!   fork, is one row);
//! - `git_held(repo, id)`: the objects each repository holds. A repository
//!   answers only these, so one cannot read another's objects by ID, and a
//!   fork copies these rows, not the objects;
//! - `git_refs(repo, name, id)`: each repository's refs.
//!
//! [`Repo::apply`] writes a write's objects and makes its ref updates in
//! one transaction, each update only when its ref holds the old value
//! (compare and swap), so a torn write leaves nothing and `main` never
//! names an object the database lacks. The database is in WAL mode with
//! `synchronous=FULL`: a committed write survives a power loss. Writes go
//! through one connection; reads through a pool of others, so page reads do
//! not wait for each other or for a write.
//!
//! The database's `user_version` is [`SCHEMA_VERSION`]; a database with a
//! newer one (a later clax's) is refused, changing nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use clax_git::repo::ATOMIC_FAILED;
use clax_git::{GitError, Object, ObjectId, ObjectKind, RefStatus, RefUpdate, Repo, RepoHost};
use rusqlite::{Connection, OptionalExtension, params};

/// The schema version a `repos.db` this build writes carries
/// (`PRAGMA user_version`).
pub const SCHEMA_VERSION: u32 = 1;

/// The file the home keeps repositories in.
pub fn repos_path(home: &clax_core::Home) -> PathBuf {
    home.root().join("repos.db")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS git_repos (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS git_objects (
    id BLOB NOT NULL UNIQUE, kind INTEGER NOT NULL, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS git_held (
    repo TEXT NOT NULL, id BLOB NOT NULL, PRIMARY KEY (repo, id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS git_held_by_id ON git_held (id);
CREATE TABLE IF NOT EXISTS git_refs (
    repo TEXT NOT NULL, name TEXT NOT NULL, id BLOB NOT NULL,
    PRIMARY KEY (repo, name)) WITHOUT ROWID;
";

type Result<T> = clax_git::Result<T>;

fn sql(e: rusqlite::Error) -> GitError {
    GitError::RepoUnavailable(format!("The repository store failed: {e}"))
}

/// Artifacts' repositories in one SQLite database. Cloning shares it.
#[derive(Clone)]
pub struct SqliteHost {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    writer: Mutex<Connection>,
    /// Idle read connections, taken for one read and given back.
    readers: Mutex<Vec<Connection>>,
}

impl std::fmt::Debug for SqliteHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteHost")
            .field("path", &self.inner.path)
            .finish_non_exhaustive()
    }
}

/// The write connection to `path`: WAL mode, switched as the store's own
/// database is ([`crate::exec::open_writer`], which retries the switch
/// while another process holds a lock), and `synchronous=FULL`.
fn connect_writer(path: &Path) -> clax_core::Result<Connection> {
    let c = crate::exec::open_writer(path)?;
    c.execute_batch("PRAGMA synchronous=FULL;")?;
    Ok(c)
}

/// A read connection to `path`, which refuses writes.
fn connect_reader(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.busy_timeout(crate::exec::BUSY_TIMEOUT)?;
    c.execute_batch("PRAGMA query_only=ON;")?;
    Ok(c)
}

impl SqliteHost {
    /// The repositories in the database at `path`, made when missing with
    /// its tables.
    ///
    /// # Errors
    /// I/O and SQLite errors; a database whose `user_version` is newer than
    /// [`SCHEMA_VERSION`] (written by a later clax), left unchanged.
    pub fn open(path: &Path) -> clax_core::Result<SqliteHost> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = connect_writer(path)?;
        let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(clax_core::CoreError::Io(std::io::Error::other(format!(
                "{} is version {version}, newer than this clax knows (version {SCHEMA_VERSION}); upgrade clax",
                path.display()
            ))));
        }
        conn.execute_batch(SCHEMA)?;
        if version < SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version={SCHEMA_VERSION}"))?;
        }
        Ok(SqliteHost {
            inner: Arc::new(Inner {
                path: path.to_path_buf(),
                writer: Mutex::new(conn),
                readers: Mutex::new(Vec::new()),
            }),
        })
    }

    /// Where the database is.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    fn writer(&self) -> MutexGuard<'_, Connection> {
        self.inner.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` on the write connection. `f` must not await: the lock is
    /// held.
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        f(&self.writer())
    }

    /// Runs `f` on a read connection of the pool (opening one when none is
    /// idle), which goes back to the pool afterwards.
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let idle = self
            .inner
            .readers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop();
        let conn = match idle {
            Some(c) => c,
            None => connect_reader(&self.inner.path).map_err(sql)?,
        };
        let out = f(&conn);
        self.inner
            .readers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(conn);
        out
    }

    /// The repository `name`, when it exists.
    pub fn repo(&self, name: &str) -> Result<Option<SqliteRepo>> {
        Ok(self.read(|c| exists(c, name))?.then(|| SqliteRepo {
            host: self.clone(),
            name: name.to_string(),
        }))
    }

    /// Whether the repository `name` exists.
    pub fn exists(&self, name: &str) -> Result<bool> {
        self.read(|c| exists(c, name))
    }

    /// Every repository's name, sorted.
    pub fn names(&self) -> Result<Vec<String>> {
        self.read(|c| {
            let mut st = c
                .prepare("SELECT name FROM git_repos ORDER BY name")
                .map_err(sql)?;
            let rows = st.query_map([], |r| r.get(0)).map_err(sql)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql)
        })
    }

    /// Renames the repository `from` to `to`, with its objects and refs, in
    /// one transaction: `not_found` when `from` is missing,
    /// `invalid_argument` when `to` exists; nothing changes on either.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.write(|c| {
            require(c, from)?;
            if exists(c, to)? {
                return Err(GitError::InvalidArgument(format!(
                    "Repository {to} already exists"
                )));
            }
            let tx = c.unchecked_transaction().map_err(sql)?;
            tx.execute("UPDATE git_repos SET name = ?2 WHERE name = ?1", [from, to])
                .map_err(sql)?;
            tx.execute("UPDATE git_held SET repo = ?2 WHERE repo = ?1", [from, to])
                .map_err(sql)?;
            tx.execute("UPDATE git_refs SET repo = ?2 WHERE repo = ?1", [from, to])
                .map_err(sql)?;
            tx.commit().map_err(sql)
        })
    }
}

fn exists(conn: &Connection, repo: &str) -> Result<bool> {
    conn.prepare_cached("SELECT 1 FROM git_repos WHERE name = ?1")
        .and_then(|mut st| st.query_row([repo], |_| Ok(())).optional())
        .map(|r| r.is_some())
        .map_err(sql)
}

fn require(conn: &Connection, repo: &str) -> Result<()> {
    if exists(conn, repo)? {
        Ok(())
    } else {
        Err(GitError::NotFound(format!("No repository {repo}")))
    }
}

fn object_id(bytes: Vec<u8>) -> rusqlite::Result<ObjectId> {
    ObjectId::from_bytes(&bytes).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Blob,
            "not a 20-byte object ID".into(),
        )
    })
}

fn refs(conn: &Connection, repo: &str) -> Result<BTreeMap<String, ObjectId>> {
    require(conn, repo)?;
    let mut st = conn
        .prepare_cached("SELECT name, id FROM git_refs WHERE repo = ?1")
        .map_err(sql)?;
    let rows = st
        .query_map([repo], |r| {
            Ok((r.get::<_, String>(0)?, object_id(r.get(1)?)?))
        })
        .map_err(sql)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql)
}

fn read_object(conn: &Connection, repo: &str, id: &ObjectId) -> Result<Option<Object>> {
    require(conn, repo)?;
    let row = conn
        .prepare_cached(
            "SELECT o.kind, o.data FROM git_held h JOIN git_objects o ON o.id = h.id
             WHERE h.repo = ?1 AND h.id = ?2",
        )
        .and_then(|mut st| {
            st.query_row(params![repo, id.as_bytes().as_slice()], |r| {
                Ok((r.get::<_, u8>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()
        })
        .map_err(sql)?;
    match row {
        None => Ok(None),
        Some((code, data)) => {
            let kind = ObjectKind::from_pack_code(code).ok_or_else(|| {
                GitError::RepoUnavailable(format!("Object {id} has an unknown type"))
            })?;
            Ok(Some(Object::new(kind, data)))
        }
    }
}

fn object_kind(conn: &Connection, repo: &str, id: &ObjectId) -> Result<Option<ObjectKind>> {
    require(conn, repo)?;
    let code = conn
        .prepare_cached(
            "SELECT o.kind FROM git_held h JOIN git_objects o ON o.id = h.id
             WHERE h.repo = ?1 AND h.id = ?2",
        )
        .and_then(|mut st| {
            st.query_row(params![repo, id.as_bytes().as_slice()], |r| {
                r.get::<_, u8>(0)
            })
            .optional()
        })
        .map_err(sql)?;
    Ok(code.and_then(ObjectKind::from_pack_code))
}

fn held(conn: &Connection, repo: &str, id: &ObjectId) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT 1 FROM git_held WHERE repo = ?1 AND id = ?2",
        params![repo, id.as_bytes().as_slice()],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}

fn ref_at(conn: &Connection, repo: &str, name: &str) -> rusqlite::Result<ObjectId> {
    let id = conn
        .query_row(
            "SELECT id FROM git_refs WHERE repo = ?1 AND name = ?2",
            [repo, name],
            |r| object_id(r.get(0)?),
        )
        .optional()?;
    Ok(id.unwrap_or(ObjectId::ZERO))
}

/// Deletes from `git_objects` each of `ids` that no repository holds.
fn drop_unheld(conn: &Connection, ids: &[ObjectId]) -> rusqlite::Result<()> {
    let mut st = conn.prepare_cached(
        "DELETE FROM git_objects WHERE id = ?1
           AND NOT EXISTS (SELECT 1 FROM git_held WHERE id = ?1)",
    )?;
    for id in ids {
        st.execute([id.as_bytes().as_slice()])?;
    }
    Ok(())
}

/// The objects `repo` holds.
fn held_ids(conn: &Connection, repo: &str) -> rusqlite::Result<Vec<ObjectId>> {
    let mut st = conn.prepare("SELECT id FROM git_held WHERE repo = ?1")?;
    let rows = st.query_map([repo], |r| object_id(r.get(0)?))?;
    rows.collect()
}

/// Writes `objects` into `repo`, then applies `updates`, each only when
/// its ref holds `old`; with `atomic`, all or none. The semantics of
/// [`clax_git::Repo::apply`], in one transaction.
fn apply(
    conn: &Connection,
    repo: &str,
    objects: &[Object],
    updates: &[RefUpdate],
    atomic: bool,
) -> Result<Vec<RefStatus>> {
    require(conn, repo)?;
    let tx = conn.unchecked_transaction().map_err(sql)?;
    for o in objects {
        let id = o.id();
        let id = id.as_bytes().as_slice();
        tx.prepare_cached("INSERT OR IGNORE INTO git_objects (id, kind, data) VALUES (?1, ?2, ?3)")
            .and_then(|mut st| st.execute(params![id, o.kind.pack_code(), o.data]))
            .map_err(sql)?;
        tx.prepare_cached("INSERT OR IGNORE INTO git_held (repo, id) VALUES (?1, ?2)")
            .and_then(|mut st| st.execute(params![repo, id]))
            .map_err(sql)?;
    }
    let check = |u: &RefUpdate| -> rusqlite::Result<RefStatus> {
        if ref_at(&tx, repo, &u.name)? != u.old {
            return Ok(Err("stale info".to_string()));
        }
        if !u.new.is_zero() && !held(&tx, repo, &u.new)? {
            return Ok(Err("missing necessary objects".to_string()));
        }
        Ok(Ok(()))
    };
    let mut statuses = updates
        .iter()
        .map(check)
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql)?;
    if atomic && statuses.iter().any(|s| s.is_err()) {
        for s in &mut statuses {
            if s.is_ok() {
                *s = Err(ATOMIC_FAILED.to_string());
            }
        }
    } else {
        for (u, s) in updates.iter().zip(&mut statuses) {
            if s.is_err() {
                continue;
            }
            // An earlier update in the same call may have moved this ref.
            if ref_at(&tx, repo, &u.name).map_err(sql)? != u.old {
                *s = Err("stale info".to_string());
                continue;
            }
            if u.new.is_zero() {
                tx.execute(
                    "DELETE FROM git_refs WHERE repo = ?1 AND name = ?2",
                    [repo, u.name.as_str()],
                )
            } else {
                tx.execute(
                    "INSERT INTO git_refs (repo, name, id) VALUES (?1, ?2, ?3)
                     ON CONFLICT (repo, name) DO UPDATE SET id = excluded.id",
                    params![repo, u.name, u.new.as_bytes().as_slice()],
                )
            }
            .map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)?;
    Ok(statuses)
}

/// One repository of a [`SqliteHost`].
pub struct SqliteRepo {
    host: SqliteHost,
    name: String,
}

impl SqliteRepo {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Repo for SqliteRepo {
    async fn read_object(&self, id: &ObjectId) -> Result<Option<Object>> {
        self.host.read(|c| read_object(c, &self.name, id))
    }

    async fn has_object(&self, id: &ObjectId) -> Result<bool> {
        Ok(self.object_kind(id).await?.is_some())
    }

    async fn object_kind(&self, id: &ObjectId) -> Result<Option<ObjectKind>> {
        self.host.read(|c| object_kind(c, &self.name, id))
    }

    async fn refs(&self) -> Result<BTreeMap<String, ObjectId>> {
        self.host.read(|c| refs(c, &self.name))
    }

    async fn apply(
        &self,
        objects: Vec<Object>,
        updates: &[RefUpdate],
        atomic: bool,
    ) -> Result<Vec<RefStatus>> {
        self.host
            .write(|c| apply(c, &self.name, &objects, updates, atomic))
    }
}

impl RepoHost for SqliteHost {
    type Repo = SqliteRepo;

    async fn open(&self, name: &str) -> Result<Option<SqliteRepo>> {
        self.repo(name)
    }

    /// `invalid_argument` when `name` exists.
    async fn create(&self, name: &str) -> Result<()> {
        self.write(|c| {
            if exists(c, name)? {
                return Err(GitError::InvalidArgument(format!(
                    "Repository {name} already exists"
                )));
            }
            c.execute("INSERT INTO git_repos (name) VALUES (?1)", [name])
                .map(drop)
                .map_err(sql)
        })
    }

    /// Copies `from`'s rows of `git_held` and `git_refs`, never its objects.
    async fn fork(&self, from: &str, to: &str) -> Result<()> {
        self.write(|c| {
            require(c, from)?;
            if exists(c, to)? {
                return Err(GitError::InvalidArgument(format!(
                    "Repository {to} already exists"
                )));
            }
            let tx = c.unchecked_transaction().map_err(sql)?;
            tx.execute("INSERT INTO git_repos (name) VALUES (?1)", [to])
                .map_err(sql)?;
            tx.execute(
                "INSERT INTO git_held (repo, id) SELECT ?1, id FROM git_held WHERE repo = ?2",
                [to, from],
            )
            .map_err(sql)?;
            tx.execute(
                "INSERT INTO git_refs (repo, name, id) SELECT ?1, name, id FROM git_refs WHERE repo = ?2",
                [to, from],
            )
            .map_err(sql)?;
            tx.commit().map_err(sql)
        })
    }

    /// Deletes `name` (nothing when it is missing) and the objects it held
    /// that no other repository holds, in one transaction.
    async fn delete(&self, name: &str) -> Result<()> {
        self.write(|c| {
            let tx = c.unchecked_transaction().map_err(sql)?;
            let ids = held_ids(&tx, name).map_err(sql)?;
            tx.execute("DELETE FROM git_refs WHERE repo = ?1", [name])
                .map_err(sql)?;
            tx.execute("DELETE FROM git_held WHERE repo = ?1", [name])
                .map_err(sql)?;
            tx.execute("DELETE FROM git_repos WHERE name = ?1", [name])
                .map_err(sql)?;
            drop_unheld(&tx, &ids).map_err(sql)?;
            tx.commit().map_err(sql)
        })
    }

    fn can_prune(&self) -> bool {
        true
    }

    /// Drops from `name` every object none of its refs reaches, and the
    /// objects no repository holds afterwards.
    async fn prune(&self, name: &str) -> Result<()> {
        self.write(|c| {
            let tx = c.unchecked_transaction().map_err(sql)?;
            let tips = refs(&tx, name)?;
            let keep =
                clax_git::reachable_from(tips.into_values(), |id| read_object(&tx, name, id))?;
            let dropped: Vec<ObjectId> = held_ids(&tx, name)
                .map_err(sql)?
                .into_iter()
                .filter(|id| !keep.contains(id))
                .collect();
            {
                let mut st = tx
                    .prepare("DELETE FROM git_held WHERE repo = ?1 AND id = ?2")
                    .map_err(sql)?;
                for id in &dropped {
                    st.execute(params![name, id.as_bytes().as_slice()])
                        .map_err(sql)?;
                }
            }
            drop_unheld(&tx, &dropped).map_err(sql)?;
            tx.commit().map_err(sql)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::content::{ContentStore, NewFile, VersionWrite, wait};
    use clax_core::working::ManualClock;
    use clax_git::Person;

    fn host() -> (tempfile::TempDir, SqliteHost) {
        let dir = tempfile::tempdir().unwrap();
        let host = SqliteHost::open(&dir.path().join("repos.db")).unwrap();
        (dir, host)
    }

    fn committer() -> Person {
        Person {
            name: "Clax".into(),
            email: "clax@localhost".into(),
        }
    }

    #[test]
    fn the_content_contract_holds_in_git_over_it() {
        let (dir, host) = host();
        let assets =
            clax_core::content::fs::FsContent::new(clax_core::Home::at(dir.path().join("home")));
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let content = clax_content_git::GitContent::new(host, assets, committer(), clock);
        wait(clax_core::content::contract::run(&content));
    }

    #[test]
    fn a_newer_database_is_refused_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repos.db");
        drop(SqliteHost::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version=2")
            .unwrap();
        let e = SqliteHost::open(&path).unwrap_err();
        assert!(e.to_string().contains("newer than this clax knows"), "{e}");
        let v: u32 = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 2);
    }

    #[test]
    fn a_rename_moves_a_repository_whole_and_refuses_a_taken_name() {
        let (_d, host) = host();
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let content = clax_content_git::GitContent::new(
            host.clone(),
            clax_core::content::memory::MemContent::new(),
            committer(),
            clock,
        );
        let id = clax_core::ArtifactId::generate();
        let w = VersionWrite {
            carry: Vec::new(),
            put: vec![NewFile {
                path: "index.html",
                bytes: b"<p>1",
                content_type: "text/html",
            }],
            ..Default::default()
        };
        wait(content.write_version(&id, 1, &w)).unwrap();
        let name = clax_git::versions::repo_name(id.as_str());
        host.rename(&name, "m-x").unwrap();
        assert!(!host.exists(&name).unwrap());
        assert_eq!(wait(content.read_file(&id, 1, "index.html")).unwrap(), None);
        wait(host.create("taken")).unwrap();
        let e = host.rename("m-x", "taken").unwrap_err();
        assert!(matches!(e, GitError::InvalidArgument(_)), "{e:?}");
        host.rename("m-x", &name).unwrap();
        assert_eq!(
            wait(content.read_file(&id, 1, "index.html"))
                .unwrap()
                .unwrap(),
            b"<p>1"
        );
        assert!(matches!(
            host.rename("gone", "elsewhere").unwrap_err(),
            GitError::NotFound(_)
        ));
    }

    #[test]
    fn a_deleted_repository_takes_only_the_objects_no_other_holds() {
        let (_d, host) = host();
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let content = clax_content_git::GitContent::new(
            host.clone(),
            clax_core::content::memory::MemContent::new(),
            committer(),
            clock,
        );
        let a = clax_core::ArtifactId::generate();
        let b = clax_core::ArtifactId::generate();
        let shared = NewFile {
            path: "index.html",
            bytes: b"<p>shared",
            content_type: "text/html",
        };
        let only_a = NewFile {
            path: "a.css",
            bytes: b"a{}",
            content_type: "text/css",
        };
        let w = |put: Vec<NewFile<'static>>| VersionWrite {
            carry: Vec::new(),
            put,
            ..Default::default()
        };
        wait(content.write_version(&a, 1, &w(vec![shared, only_a]))).unwrap();
        wait(content.write_version(&b, 1, &w(vec![shared]))).unwrap();
        let count = |h: &SqliteHost| -> i64 {
            h.read(|c| {
                c.query_row("SELECT count(*) FROM git_objects", [], |r| r.get(0))
                    .map_err(sql)
            })
            .unwrap()
        };
        let before = count(&host);
        wait(content.delete_artifact(&a)).unwrap();
        // a's tree, commit and a.css go; the shared blob stays for b.
        assert_eq!(count(&host), before - 3);
        assert_eq!(
            wait(content.read_file(&b, 1, "index.html"))
                .unwrap()
                .unwrap(),
            b"<p>shared"
        );
    }
}
