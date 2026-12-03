//! A [`PageStore`] in a SQLite-backed Durable Object's own SQL storage
//! (`ctx.storage.sql`), committing through `ctx.storage.transactionSync`.
//!
//! The storage keeps two tables:
//!
//! - `_clax_vfs_files(file, size)`: each database file's size in bytes;
//! - `_clax_vfs_chunks(file, idx, data)`: chunk `idx` of the file, as a
//!   blob of [`clax_do_vfs::CHUNK_SIZE`] bytes.
//!
//! Every call is synchronous: `sql.exec` and `transactionSync` run within
//! the caller's turn, so the Rust SQLite connection on top stays synchronous.
//! The Durable Object's output gate holds every response and outgoing
//! message until the storage has made the turn's writes durable.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, Weak};

use clax_core::CoreError;
use clax_do_vfs::{Chunks, PageStore, StoreError};
use clax_pack_run::{ScratchDocs, Seed, TrialStores};
use clax_store::app_data::AppData;
use js_sys::{Function, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use worker::{SqlStorage, SqlStorageValue, Storage};

/// Database files in one Durable Object's storage.
pub struct DoPageStore {
    storage: Storage,
    sql: SqlStorage,
}

fn err(e: impl std::fmt::Display) -> StoreError {
    e.to_string()
}

fn js_err(e: JsValue) -> StoreError {
    e.as_string()
        .or_else(|| {
            e.dyn_ref::<js_sys::Error>()
                .map(|e| String::from(e.message()))
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// Runs a statement to completion, discarding any rows.
pub(crate) fn run(sql: &SqlStorage, query: &str, args: Vec<JsValue>) -> worker::Result<()> {
    for row in sql.exec_raw(query, args)?.raw() {
        row?;
    }
    Ok(())
}

impl DoPageStore {
    /// The store in `storage`, creating its tables if they are absent.
    pub fn new(storage: Storage) -> worker::Result<Self> {
        let sql = storage.sql();
        run(
            &sql,
            "CREATE TABLE IF NOT EXISTS _clax_vfs_files (
                 file TEXT PRIMARY KEY, size INTEGER NOT NULL)",
            vec![],
        )?;
        run(
            &sql,
            "CREATE TABLE IF NOT EXISTS _clax_vfs_chunks (
                 file TEXT NOT NULL, idx INTEGER NOT NULL, data BLOB NOT NULL,
                 PRIMARY KEY (file, idx)) WITHOUT ROWID",
            vec![],
        )?;
        Ok(DoPageStore { storage, sql })
    }

    /// Chunk rows the store holds for `file`.
    pub fn chunk_rows(&self, file: &str) -> worker::Result<i64> {
        let rows = self
            .sql
            .exec(
                "SELECT count(*) FROM _clax_vfs_chunks WHERE file = ?",
                vec![file.into()],
            )?
            .raw()
            .next()
            .transpose()?;
        Ok(match rows.as_deref() {
            Some([SqlStorageValue::Integer(n)]) => *n,
            _ => 0,
        })
    }

    /// Bytes of the Durable Object's whole SQLite storage.
    pub fn database_size(&self) -> usize {
        self.sql.database_size()
    }
}

/// Runs `f` inside `storage.transactionSync`: if it fails, the storage rolls
/// back every write it made.
pub(crate) fn transaction_sync(
    storage: &Storage,
    f: impl FnOnce() -> Result<(), JsValue> + 'static,
) -> Result<(), StoreError> {
    let raw: &JsValue = storage.as_raw();
    let run_sync: Function = Reflect::get(raw, &"transactionSync".into())
        .map_err(js_err)?
        .dyn_into()
        .map_err(|_| "ctx.storage.transactionSync is not a function".to_owned())?;
    let mut f = Some(f);
    let callback = Closure::<dyn FnMut() -> Result<(), JsValue>>::new(move || {
        f.take().map_or(Ok(()), |f| f())
    });
    run_sync
        .call1(raw, callback.as_ref())
        .map(drop)
        .map_err(js_err)
}

impl PageStore for DoPageStore {
    fn size(&self, file: &str) -> Result<Option<u64>, StoreError> {
        let row = self
            .sql
            .exec(
                "SELECT size FROM _clax_vfs_files WHERE file = ?",
                vec![file.into()],
            )
            .map_err(err)?
            .raw()
            .next()
            .transpose()
            .map_err(err)?;
        match row.as_deref() {
            None => Ok(None),
            Some([SqlStorageValue::Integer(n)]) => Ok(Some(*n as u64)),
            Some(other) => Err(format!("{file}: unexpected size row {other:?}")),
        }
    }

    fn read_chunk(&self, file: &str, index: u64) -> Result<Option<Vec<u8>>, StoreError> {
        let row = self
            .sql
            .exec(
                "SELECT data FROM _clax_vfs_chunks WHERE file = ? AND idx = ?",
                vec![file.into(), (index as i64).into()],
            )
            .map_err(err)?
            .raw()
            .next()
            .transpose()
            .map_err(err)?;
        match row {
            None => Ok(None),
            Some(mut v) => match v.pop() {
                Some(SqlStorageValue::Blob(b)) => Ok(Some(b)),
                other => Err(format!("{file}#{index}: unexpected chunk {other:?}")),
            },
        }
    }

    fn commit(
        &self,
        file: &str,
        size: u64,
        chunks: &Rc<Chunks>,
        keep_below: u64,
    ) -> Result<(), StoreError> {
        // The closure must be 'static, so it holds a clone of the `Rc`,
        // dropped when `transaction_sync` drops the closure. Each chunk is
        // copied into a JS array only for its own statement, so at most one
        // chunk is held twice at a time.
        let file = JsValue::from(file);
        let chunks = Rc::clone(chunks);
        let sql = self.sql.clone();
        transaction_sync(&self.storage, move || {
            let e = |e: worker::Error| JsValue::from(js_sys::Error::new(&e.to_string()));
            for (idx, data) in chunks.iter() {
                run(
                    &sql,
                    "INSERT INTO _clax_vfs_chunks (file, idx, data) VALUES (?, ?, ?)
                     ON CONFLICT (file, idx) DO UPDATE SET data = excluded.data",
                    vec![
                        file.clone(),
                        JsValue::from(*idx as f64),
                        Uint8Array::from(data.as_slice()).into(),
                    ],
                )
                .map_err(e)?;
            }
            run(
                &sql,
                "DELETE FROM _clax_vfs_chunks WHERE file = ? AND idx >= ?",
                vec![file.clone(), JsValue::from(keep_below as f64)],
            )
            .map_err(e)?;
            run(
                &sql,
                "INSERT INTO _clax_vfs_files (file, size) VALUES (?, ?)
                 ON CONFLICT (file) DO UPDATE SET size = excluded.size",
                vec![file, JsValue::from(size as f64)],
            )
            .map_err(e)
        })
    }

    fn delete(&self, file: &str) -> Result<(), StoreError> {
        let file = JsValue::from(file);
        let sql = self.sql.clone();
        transaction_sync(&self.storage, move || {
            let e = |e: worker::Error| JsValue::from(js_sys::Error::new(&e.to_string()));
            run(
                &sql,
                "DELETE FROM _clax_vfs_chunks WHERE file = ?",
                vec![file.clone()],
            )
            .map_err(e)?;
            run(
                &sql,
                "DELETE FROM _clax_vfs_files WHERE file = ?",
                vec![file],
            )
            .map_err(e)
        })
    }
}

impl DoPageStore {
    /// The database files the store holds whose names start with `prefix`.
    ///
    /// # Errors
    /// The storage's.
    pub fn files_under(&self, prefix: &str) -> worker::Result<Vec<String>> {
        let mut out = Vec::new();
        for row in self
            .sql
            .exec_raw(
                "SELECT file FROM _clax_vfs_files WHERE substr(file, 1, length(?1)) = ?1
                 ORDER BY file",
                vec![prefix.into()],
            )?
            .raw()
        {
            if let [SqlStorageValue::String(f)] = row?.as_slice() {
                out.push(f.clone());
            }
        }
        Ok(out)
    }
}

/// The scratch stores of evals' trials (`clax_pack_run::TrialStores`) as
/// database files in the instance object's own storage, through the VFS
/// (`clax_do_vfs`): trial `n` of eval `E` is the file `eval/E/n.db`, kept
/// in the same tables as the instance's own database, so removing an
/// eval's files deletes their chunks there. A trial's store open in the
/// isolate is shared by every open of it while one lives: the VFS gives a
/// file one connection, and a second open would cut the first one off.
pub struct DoTrialStores {
    pages: worker::send::SendWrapper<Rc<DoPageStore>>,
    open: Mutex<HashMap<String, Weak<ScratchDocs>>>,
}

/// The prefix of every trial store's file.
const EVALS: &str = "eval/";

impl DoTrialStores {
    /// The trial stores in `storage`, the instance object's.
    ///
    /// # Errors
    /// The storage's (its VFS tables could not be made).
    pub fn new(storage: Storage) -> worker::Result<DoTrialStores> {
        Ok(DoTrialStores {
            pages: worker::send::SendWrapper::new(Rc::new(DoPageStore::new(storage)?)),
            open: Mutex::default(),
        })
    }

    fn file(eval: &str, n: u32) -> String {
        format!("{EVALS}{eval}/{n}.db")
    }

    fn io(e: impl std::fmt::Display) -> CoreError {
        CoreError::Io(std::io::Error::other(e.to_string()))
    }

    /// The store of `file`: the live one when there is one, else opened
    /// now (made when missing).
    fn store(&self, file: &str) -> clax_core::Result<Arc<ScratchDocs>> {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = open.get(file).and_then(Weak::upgrade) {
            return Ok(live);
        }
        let pages: Rc<dyn PageStore> = (*self.pages).clone();
        let (conn, held) = clax_do_vfs::open(file, pages)?.into_parts();
        let data = AppData::open_on(conn, ScratchDocs::clock())?;
        let docs = Arc::new(ScratchDocs::on_host(data, Box::new(held)));
        open.retain(|_, w| w.strong_count() > 0);
        open.insert(file.to_string(), Arc::downgrade(&docs));
        Ok(docs)
    }
}

impl TrialStores for DoTrialStores {
    fn make(&self, eval: &str, n: u32, seed: &Seed) -> clax_core::Result<()> {
        self.store(&Self::file(eval, n))?.seed_once(seed)
    }

    fn open(&self, eval: &str, n: u32) -> clax_core::Result<Arc<ScratchDocs>> {
        let file = Self::file(eval, n);
        if self.pages.size(&file).map_err(Self::io)?.is_none() {
            return Err(CoreError::NotFound);
        }
        self.store(&file)
    }

    fn remove(&self, eval: &str) -> clax_core::Result<()> {
        let files = self
            .pages
            .files_under(&format!("{EVALS}{eval}/"))
            .map_err(Self::io)?;
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        for f in files {
            open.remove(&f);
            self.pages.delete(&f).map_err(Self::io)?;
        }
        Ok(())
    }

    fn evals(&self) -> clax_core::Result<Vec<String>> {
        let mut out: Vec<String> = self
            .pages
            .files_under(EVALS)
            .map_err(Self::io)?
            .iter()
            .filter_map(|f| Some(f.strip_prefix(EVALS)?.split_once('/')?.0.to_string()))
            .collect();
        out.dedup();
        Ok(out)
    }
}

/// The test route `/_worker/eval-stores` (`crate::instance`): with
/// `make` (`POST`, the query `eval=<ID>&trials=<n>`), makes trials 1 to
/// `n` of eval `<ID>` in `stores`, each seeded with one document, as an
/// eval's start makes them before its eval is written (so an ID no kept
/// eval names is a start cut short); then answers `{evals, files,
/// chunks}`: the evals with a store, their database files, and the chunk
/// rows those files hold in `storage`.
pub fn eval_stores_probe(
    storage: Storage,
    stores: &dyn TrialStores,
    make: Option<&str>,
) -> worker::Result<worker::Response> {
    let fail = |e: &dyn std::fmt::Display| worker::Response::error(e.to_string(), 500);
    if let Some(query) = make {
        let arg = |k: &str| {
            query
                .split('&')
                .find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='))
                .unwrap_or_default()
                .to_string()
        };
        let (eval, trials) = (arg("eval"), arg("trials").parse::<u32>().unwrap_or(1));
        let seed: Seed = serde_json::from_value(serde_json::json!({
            "cards": {"c1": {"title": "seeded"}}
        }))
        .map_err(|e| worker::Error::RustError(e.to_string()))?;
        for n in 1..=trials {
            if let Err(e) = stores.make(&eval, n, &seed) {
                return fail(&e);
            }
        }
    }
    let pages = DoPageStore::new(storage)?;
    let evals = match stores.evals() {
        Ok(e) => e,
        Err(e) => return fail(&e),
    };
    let files = pages.files_under(EVALS)?;
    let mut chunks = 0;
    for f in &files {
        chunks += pages.chunk_rows(f)?;
    }
    worker::Response::from_json(&serde_json::json!({
        "evals": evals,
        "files": files,
        "chunks": chunks,
    }))
}
