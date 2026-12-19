//! Each clax's documents in its app object (the access design of
//! 2026-12-17, "Access lives with the clax", question 2): the store of a
//! clax's `db` documents (`clax_store::app_data::AppData`) is a database
//! file in its artifact's object's own storage (`crate::clax`, the file
//! `docs-<object ID>.db` beside its copy's), held by [`ObjectDocs`].
//!
//! - The object's own server reads and writes it in process: its app data
//!   host is [`ObjectHost`] (wrapped as before, `MovingAppData::without_audit`
//!   over `NoImport`), so a site's document request calls no other object.
//! - The instance reaches it through the object: its host is [`AppDocs`],
//!   which carries each `AppDataOp` to `POST /_internal/clax/app-data`
//!   there (`crate::clax`), wrapped in `MovingAppData` as before, so the
//!   instance still moves rows it holds, hands out viewer folds and copies
//!   the audit records of its own changes; a site's changes still reach it
//!   through the object's outbox (`clax_http::clax_link`).
//!
//! # The move from the store's own object
//!
//! Before this, each clax's documents were in a Durable Object of their
//! own (`crate::app_data::AppDataDo`). An object takes them over at its
//! first document operation of any kind (from its server or from the
//! instance), and the instance's alarm asks every clax that has documents
//! in turn ([`pass`]). [`ObjectDocs::ensure_moved`] moves them under the
//! object's one move lock, every step its own commit, recorded in the
//! object's storage ([`DOCS_MOVED_KEY`]):
//!
//! 1. **hand-over**: the old object seals itself and answers the bytes of
//!    its store's file, a batch at a time (`HandOver`); the object writes
//!    each batch into its own file as it comes. The seal and the first
//!    batch's read are one synchronous turn of the old object, so its file
//!    does not change after the first batch: every later batch reads the
//!    same file. One with no store answers so, sealed all the same.
//! 2. **imported**: once the last batch is written, the mark says the
//!    object's file holds the documents; from here every operation runs
//!    on it.
//! 3. **release**: the old object deletes its file, keeping its seal.
//! 4. **moved**: the mark says so; the old object is never called again
//!    for this clax.
//!
//! A crash at any step leaves a state the next operation, or the pass,
//! finishes: before the mark says imported, the copy starts over (the
//! partial file deleted first), from a sealed object whose file has not
//! changed; after, the release is asked again (it deletes a file that is
//! gone, which changes nothing) until it answers, then the mark says
//! moved. The file is copied byte for byte, so the documents keep their
//! versions, authors, leases, audit records, sequence and fold mark: the
//! move changes nothing a caller can see and writes no audit record.
//!
//! **A write that races the move.** In this build every document
//! operation reaches the clax's object, where it waits on the move lock
//! and runs on the moved file once the move ends: it lands after every
//! document the old object held, at the next version. A write that
//! reaches the old object itself (only a build older than this one sends
//! any, during its rollout) either ran before the seal, and so is in the
//! file the object copies, or comes after it and is refused
//! (`crate::app_data::LegacyDocs::apply`): it fails, and is never lost
//! silently.
//!
//! When the artifact is deleted the object's erase ([`ObjectDocs::before_erase`])
//! erases the old object too while the documents have not moved, before
//! its own storage goes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use clax_core::{ArtifactId, CoreError};
use clax_do_vfs::{CHUNK_SIZE, Chunks, PageStore};
use clax_store::app_data::{AppData, AppDataOp, AppDataReply, WireError};

/// The object's storage key of where its documents' move stands: absent
/// before it, [`IMPORTED`] once its file holds them, [`MOVED`] once the
/// old object let go of them.
pub(crate) const DOCS_MOVED_KEY: &str = "docs_moved";
const IMPORTED: &str = "imported";
const MOVED: &str = "moved";
/// The most bytes of a file one hand-over answer carries.
pub(crate) const HAND_OVER_BYTES: usize = 2 << 20;

/// Where a clax's documents' move stands (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    /// Not begun, or a copy cut short: the old object may hold them.
    Owed,
    /// The object's file holds them; the old object's is still to go.
    Imported,
    /// Done: the old object is not called again.
    Moved,
}

/// A batch of a store's file, as the old object hands it over.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct HandOver {
    /// The file's size; `None` when the old object holds no store.
    pub(crate) size: Option<u64>,
    /// Chunks by index (a chunk never written is left out: it reads as
    /// zeros).
    pub(crate) chunks: Vec<(u64, Vec<u8>)>,
    /// The index the next batch starts at; `None` after the last.
    pub(crate) next: Option<u64>,
}

/// [`HandOver`] on the wire: each chunk in base64.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct WireHandOver {
    size: Option<u64>,
    chunks: Vec<(u64, String)>,
    next: Option<u64>,
}

impl From<&HandOver> for WireHandOver {
    fn from(h: &HandOver) -> WireHandOver {
        let b64 = base64::engine::general_purpose::STANDARD;
        WireHandOver {
            size: h.size,
            chunks: h.chunks.iter().map(|(i, c)| (*i, b64.encode(c))).collect(),
            next: h.next,
        }
    }
}

impl TryFrom<WireHandOver> for HandOver {
    type Error = String;

    fn try_from(w: WireHandOver) -> Result<HandOver, String> {
        let b64 = base64::engine::general_purpose::STANDARD;
        let chunks = w
            .chunks
            .into_iter()
            .map(|(i, c)| match b64.decode(c) {
                Ok(b) if b.len() == CHUNK_SIZE => Ok((i, b)),
                Ok(b) => Err(format!("chunk {i} has {} bytes", b.len())),
                Err(e) => Err(format!("chunk {i}: {e}")),
            })
            .collect::<Result<_, _>>()?;
        Ok(HandOver {
            size: w.size,
            chunks,
            next: w.next,
        })
    }
}

/// The batch of `file` in `pages` from chunk `from`, at most `max_bytes`
/// of chunks (one at least).
///
/// # Errors
/// The store's.
pub(crate) fn hand_over_from(
    pages: &dyn PageStore,
    file: &str,
    from: u64,
    max_bytes: usize,
) -> Result<HandOver, String> {
    let Some(size) = pages.size(file)? else {
        return Ok(HandOver::default());
    };
    let count = size.div_ceil(CHUNK_SIZE as u64);
    let per = (max_bytes / CHUNK_SIZE).max(1) as u64;
    let end = count.min(from.saturating_add(per));
    let mut chunks = Vec::new();
    for i in from..end {
        if let Some(c) = pages.read_chunk(file, i)? {
            chunks.push((i, c));
        }
    }
    Ok(HandOver {
        size: Some(size),
        chunks,
        next: (end < count).then_some(end),
    })
}

/// The old object of a clax's documents, as the move calls it.
#[async_trait::async_trait(?Send)]
pub(crate) trait OldDocs {
    /// Seals the old object, and answers its file's batch from chunk
    /// `from`.
    async fn hand_over(&self, aid: &ArtifactId, from: u64) -> Result<HandOver, String>;
    /// Deletes its file, keeping the seal.
    async fn release(&self, aid: &ArtifactId) -> Result<(), String>;
    /// Erases everything it keeps, for a deleted artifact.
    async fn erase(&self, aid: &ArtifactId) -> Result<(), String>;
}

/// One value kept in an object's storage.
pub(crate) trait Mark {
    fn get(&self) -> Result<Option<String>, String>;
    fn put(&self, value: &str) -> Result<(), String>;
}

/// What makes the object's page store at its first use: none is made (and
/// no table) by an object that never touches its documents.
pub(crate) type MakePages = Box<dyn Fn() -> Result<Rc<dyn PageStore>, String>>;

/// A store as one object holds it, open.
pub(crate) struct Opened {
    pub(crate) data: AppData,
    /// Dropped after `data`'s connection: keeps the file in the VFS.
    _db: clax_do_vfs::Registered,
}

/// `file` in `pages` opened as a store: `None` when it does not exist and
/// `create` is false.
pub(crate) fn open_store(
    pages: Rc<dyn PageStore>,
    file: &str,
    create: bool,
) -> Result<Option<Opened>, CoreError> {
    if !create && pages.size(file).map_err(io)?.is_none() {
        return Ok(None);
    }
    let (conn, db) = clax_do_vfs::open(file, pages)?.into_parts();
    let clock: Arc<dyn clax_core::working::Clock> = Arc::new(clax_core::working::SystemClock);
    Ok(Some(Opened {
        data: AppData::open_on(conn, clock)?,
        _db: db,
    }))
}

fn io(e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(std::io::Error::other(e.to_string()))
}

/// A clax's documents in its object (see the module docs).
pub(crate) struct ObjectDocs {
    file: String,
    make_pages: MakePages,
    pages: RefCell<Option<Rc<dyn PageStore>>>,
    mark: Box<dyn Mark>,
    old: Box<dyn OldDocs>,
    /// The one move at a time; every operation waits for it.
    moving: futures_util::lock::Mutex<()>,
    /// [`DOCS_MOVED_KEY`] as last read or written.
    known: Cell<Option<Move>>,
    opened: RefCell<Option<Rc<Opened>>>,
}

/// What the test route that forgets an object's copy keeps of its
/// documents ([`ObjectDocs::kept`]).
pub(crate) struct Kept {
    mark: Option<String>,
    file: Option<(u64, Chunks)>,
}

impl ObjectDocs {
    /// The documents in `file`, kept in the pages `make_pages` makes, their
    /// move recorded by `mark`, moved from `old`.
    pub(crate) fn new(
        file: String,
        make_pages: MakePages,
        mark: Box<dyn Mark>,
        old: Box<dyn OldDocs>,
    ) -> ObjectDocs {
        ObjectDocs {
            file,
            make_pages,
            pages: RefCell::new(None),
            mark,
            old,
            moving: futures_util::lock::Mutex::new(()),
            known: Cell::new(None),
            opened: RefCell::new(None),
        }
    }

    fn pages(&self) -> Result<Rc<dyn PageStore>, CoreError> {
        if let Some(p) = self.pages.borrow().as_ref() {
            return Ok(p.clone());
        }
        let p = (self.make_pages)().map_err(io)?;
        *self.pages.borrow_mut() = Some(p.clone());
        Ok(p)
    }

    /// Where the move stands.
    pub(crate) fn state(&self) -> Result<Move, CoreError> {
        if let Some(m) = self.known.get() {
            return Ok(m);
        }
        let m = match self.mark.get().map_err(io)?.as_deref() {
            Some(MOVED) => Move::Moved,
            Some(IMPORTED) => Move::Imported,
            _ => Move::Owed,
        };
        self.known.set(Some(m));
        Ok(m)
    }

    fn set(&self, m: Move) -> Result<(), CoreError> {
        let v = match m {
            Move::Moved => MOVED,
            Move::Imported => IMPORTED,
            Move::Owed => return Err(io("a move is never marked owed")),
        };
        // Unknown until written: a failed write is read again.
        self.known.set(None);
        self.mark.put(v).map_err(io)?;
        self.known.set(Some(m));
        Ok(())
    }

    /// Moves `aid`'s documents here, unless they moved (see the module
    /// docs' The move).
    ///
    /// # Errors
    /// The old object's or the storage's, before the documents are here.
    pub(crate) async fn ensure_moved(&self, aid: &ArtifactId) -> Result<(), CoreError> {
        if self.state()? == Move::Moved {
            return Ok(());
        }
        let _held = self.moving.lock().await;
        if self.state()? == Move::Owed {
            let had = self.take_over(aid).await?;
            self.set(if had { Move::Imported } else { Move::Moved })?;
        }
        if self.state()? == Move::Imported {
            // The documents are here: a release that fails is asked again
            // by the next operation, which runs all the same.
            match self.old.release(aid).await {
                Ok(()) => self.set(Move::Moved)?,
                Err(e) => {
                    tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's old documents object kept its file")
                }
            }
        }
        Ok(())
    }

    /// Copies the old object's file into the object's own, from its first
    /// batch; whether it held a store.
    async fn take_over(&self, aid: &ArtifactId) -> Result<bool, CoreError> {
        let pages = self.pages()?;
        self.opened.borrow_mut().take();
        // What a move cut short copied goes first: the copy starts over.
        pages.delete(&self.file).map_err(io)?;
        let mut from = 0;
        let mut size = None;
        loop {
            let h = self.old.hand_over(aid, from).await.map_err(io)?;
            let Some(s) = h.size else {
                if size.is_some() {
                    return Err(io("the old documents object let go of its file mid-move"));
                }
                return Ok(false);
            };
            if size.is_some_and(|k| k != s) {
                return Err(io("the old documents object's file changed mid-move"));
            }
            size = Some(s);
            let chunks: Chunks = h.chunks.into_iter().collect();
            pages
                .commit(
                    &self.file,
                    s,
                    &Rc::new(chunks),
                    s.div_ceil(CHUNK_SIZE as u64),
                )
                .map_err(io)?;
            match h.next {
                None => return Ok(true),
                Some(n) if n > from => from = n,
                Some(_) => return Err(io("a hand-over did not move forward")),
            }
        }
    }

    /// The store, opened now when it is not yet; `None` when the object
    /// holds none and `create` is false.
    fn store(&self, create: bool) -> Result<Option<Rc<Opened>>, CoreError> {
        if let Some(o) = self.opened.borrow().as_ref() {
            return Ok(Some(o.clone()));
        }
        let Some(o) = open_store(self.pages()?, &self.file, create)? else {
            return Ok(None);
        };
        let o = Rc::new(o);
        *self.opened.borrow_mut() = Some(o.clone());
        Ok(Some(o))
    }

    /// `op` on `aid`'s documents, once they moved here: a failure is the
    /// reply's [`AppDataReply::Error`]; `NotFound` when the object holds
    /// no store and `op` is not an import, which alone makes one.
    pub(crate) async fn call(&self, aid: &ArtifactId, op: AppDataOp) -> AppDataReply {
        if let Err(e) = self.ensure_moved(aid).await {
            return AppDataReply::Error(WireError::from(&e));
        }
        let create = matches!(op, AppDataOp::Import { .. });
        match self.store(create) {
            Ok(Some(o)) => o.data.apply(op),
            Ok(None) => AppDataReply::Error(WireError::from(&CoreError::NotFound)),
            Err(e) => AppDataReply::Error(WireError::from(&e)),
        }
    }

    /// Where the documents are, read without a move: `{moved, store,
    /// doc}`, `moved` one of `owed`, `imported` and `moved`, `store`
    /// whether the object holds a store (never while owed: a copy cut
    /// short is no store), and the document at `path` there, read as the
    /// owner (`null` when there is none).
    ///
    /// # Errors
    /// The storage's.
    pub(crate) fn probe(&self, path: &str) -> Result<serde_json::Value, CoreError> {
        let state = self.state()?;
        let opened = match state {
            Move::Owed => None,
            _ => self.store(false)?,
        };
        let doc = match &opened {
            Some(o) if !path.is_empty() => {
                let owner = clax_core::db::Caller::new(clax_core::db::Level::Owner, None);
                o.data
                    .apply(AppDataOp::Get {
                        caps: serde_json::json!({"db": {}}),
                        path: path.to_string(),
                        caller: clax_store::app_data::WireCaller::from(&owner),
                    })
                    .checked()?
                    .into_doc()?
                    .map(|(doc, _)| doc)
            }
            _ => None,
        };
        Ok(serde_json::json!({
            "moved": match state {
                Move::Owed => "owed",
                Move::Imported => "imported",
                Move::Moved => "moved",
            },
            "store": opened.is_some(),
            "doc": doc,
        }))
    }

    /// Before the object's storage is erased (its artifact deleted): the
    /// old object erased too while the documents have not moved, and the
    /// store let go of.
    ///
    /// # Errors
    /// The old object's: the erase is to be asked again.
    pub(crate) async fn before_erase(&self, aid: &ArtifactId) -> Result<(), CoreError> {
        let _held = self.moving.lock().await;
        self.opened.borrow_mut().take();
        if self.state()? != Move::Moved {
            self.old.erase(aid).await.map_err(io)?;
        }
        self.forget_memory();
        Ok(())
    }

    /// Forgets what the object holds in memory (its storage is about to go
    /// or was replaced): the next operation reads it again.
    pub(crate) fn forget_memory(&self) {
        self.opened.borrow_mut().take();
        self.pages.borrow_mut().take();
        self.known.set(None);
    }

    /// The documents' file and mark, read whole, for [`Self::restore`].
    ///
    /// # Errors
    /// The storage's.
    pub(crate) fn kept(&self) -> Result<Kept, CoreError> {
        let mark = self.mark.get().map_err(io)?;
        let pages = self.pages()?;
        let file = match pages.size(&self.file).map_err(io)? {
            None => None,
            Some(size) => {
                let mut chunks = Chunks::new();
                for i in 0..size.div_ceil(CHUNK_SIZE as u64) {
                    if let Some(c) = pages.read_chunk(&self.file, i).map_err(io)? {
                        chunks.insert(i, c);
                    }
                }
                Some((size, chunks))
            }
        };
        Ok(Kept { mark, file })
    }

    /// Writes `kept` back, after the storage was deleted.
    ///
    /// # Errors
    /// The storage's.
    pub(crate) fn restore(&self, kept: Kept) -> Result<(), CoreError> {
        self.forget_memory();
        if let Some((size, chunks)) = kept.file {
            let count = size.div_ceil(CHUNK_SIZE as u64);
            self.pages()?
                .commit(&self.file, size, &Rc::new(chunks), count)
                .map_err(io)?;
        }
        if let Some(m) = kept.mark {
            self.mark.put(&m).map_err(io)?;
        }
        Ok(())
    }
}

/// A clax's own server's app data host: its object's documents, in
/// process ([`ObjectDocs::call`]).
pub(crate) struct ObjectHost(pub(crate) worker::send::SendWrapper<Rc<ObjectDocs>>);

/// The calls hold the object's own values, which are not `Send`; a Worker
/// runs on one thread, so [`worker::send::SendFuture`] meets the trait's
/// bound natively (for the crate's native build) as on wasm32.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl clax_http::app_data_host::AppDataHost for ObjectHost {
    async fn call(&self, aid: &ArtifactId, op: AppDataOp) -> clax_core::Result<AppDataReply> {
        let docs = self.0.0.clone();
        let aid = aid.clone();
        worker::send::SendFuture::new(async move { docs.call(&aid, op).await.checked() }).await
    }
}

/// An operation on a clax's documents as the instance sends it to its
/// object (`POST /_internal/clax/app-data`).
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct DocsCall {
    pub(crate) artifact: String,
    pub(crate) op: AppDataOp,
}

/// The instance's app data host on the Worker: each clax's documents in
/// its object (`crate::clax::ClaxArtifactDo`), reached by
/// `get_by_name(<artifact ID>)`.
pub struct AppDocs {
    env: worker::send::SendWrapper<worker::Env>,
}

impl AppDocs {
    pub fn new(env: worker::Env) -> AppDocs {
        AppDocs {
            env: worker::send::SendWrapper(env),
        }
    }

    /// POSTs `body` to `path` on `aid`'s object; the answer when it is 200.
    async fn post(
        &self,
        aid: &ArtifactId,
        path: &str,
        body: String,
    ) -> worker::Result<worker::Response> {
        let stub = self
            .env
            .0
            .durable_object(crate::clax::CLAX_BINDING)?
            .get_by_name(aid.as_str())?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = worker::Request::new_with_init(
            &format!("http://{}{path}", crate::clax::CLAX_INTERNAL),
            &init,
        )?;
        let mut res = stub.fetch_with_request(req).await?;
        if res.status_code() != 200 {
            let text = res.text().await.unwrap_or_default();
            return Err(worker::Error::RustError(format!(
                "the object of {aid} answered {path} with {}: {text}",
                res.status_code()
            )));
        }
        Ok(res)
    }
}

/// The calls hold the runtime's objects, which are not `Send`; a Worker
/// runs on one thread, so [`worker::send::SendFuture`] meets the trait's
/// bound natively (for the crate's native build) as on wasm32.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl clax_http::app_data_host::AppDataHost for AppDocs {
    async fn call(&self, aid: &ArtifactId, op: AppDataOp) -> clax_core::Result<AppDataReply> {
        let body = serde_json::to_string(&DocsCall {
            artifact: aid.as_str().to_string(),
            op,
        })
        .map_err(io)?;
        worker::send::SendFuture::new(async move {
            let mut res = self
                .post(aid, crate::clax::DOCS_CALL_PATH, body)
                .await
                .map_err(io)?;
            let reply: AppDataReply = res.json().await.map_err(io)?;
            reply.checked()
        })
        .await
    }

    /// Erases `aid`'s object, its documents with it (and the old object's
    /// while they had not moved): only ever for a deleted artifact.
    async fn erase(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        worker::send::SendFuture::new(async move {
            self.post(aid, crate::clax::ERASE_PATH, body)
                .await
                .map(drop)
                .map_err(io)
        })
        .await
    }
}

/// The instance's storage key of where its pass over the claxen with
/// documents stands ([`pass`]): the last artifact ID it asked, or
/// [`PASS_DONE`].
pub(crate) const DOCS_PASS_KEY: &str = "docs_pass";
/// [`DOCS_PASS_KEY`] once every clax was asked.
pub(crate) const PASS_DONE: &str = "done";

/// Where the pass stands, as the instance's storage keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PassAt {
    /// After this artifact ID (from the start when `None`).
    After(Option<String>),
    Done,
}

impl PassAt {
    pub(crate) fn of(kept: Option<&str>) -> PassAt {
        match kept {
            Some(PASS_DONE) => PassAt::Done,
            other => PassAt::After(other.map(str::to_string)),
        }
    }
}

/// One step of the pass over every clax whose documents a store keeps or
/// the instance still holds (`Store::app_data_kept_after`), from where
/// `at` says: asks each of up to `limit` of them a document operation
/// that changes nothing (`AppDataOp::FoldMark`, through `host`, the
/// instance's own), which moves its documents into its object first.
/// What the pass should keep (`kept`): the next place, or done when none
/// was left; `None` to keep nothing (a `limit` of 0 holds the pass where
/// it is). Stops at the first failure, logged, and keeps the place before
/// it, so the next alarm asks it again. And how many moved.
pub(crate) async fn pass(
    store: &Arc<clax_store::Store>,
    host: &dyn clax_http::app_data_host::AppDataHost,
    at: &PassAt,
    limit: usize,
) -> (Option<PassAt>, usize) {
    let PassAt::After(after) = at else {
        return (None, 0);
    };
    if limit == 0 {
        return (None, 0);
    }
    let from = after.clone();
    let due = match store
        .call(move |st| st.app_data_kept_after(from.as_deref(), limit))
        .await
    {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "the claxen whose documents are to move were not read");
            return (None, 0);
        }
    };
    if due.is_empty() {
        tracing::info!("every clax's documents are in its own object");
        return (Some(PassAt::Done), 0);
    }
    let mut last = None;
    let mut moved = 0;
    for aid in &due {
        match host.call(aid, AppDataOp::FoldMark).await {
            Ok(_) => moved += 1,
            Err(CoreError::NotFound) => {}
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a clax's documents did not move to its object");
                break;
            }
        }
        last = Some(aid.as_str().to_string());
    }
    (last.map(|l| PassAt::After(Some(l))), moved)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
