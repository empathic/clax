//! Where each artifact's documents were kept before they moved into its
//! own object (`crate::app_docs`): [`AppDataDo`], a SQLite-backed object
//! named by the artifact's ID (`APP_DATA`, `get_by_name(<artifact ID>)`),
//! its store (`clax_store::app_data::AppData`) in its own storage through
//! the VFS ([`DoPageStore`]). This build keeps documents there no more: an
//! artifact's object takes them over ([`WorkerOldDocs`], the module docs'
//! The move in `crate::app_docs`), and the class stays bound until every
//! clax's have moved, because Cloudflare keeps a class's data only while
//! the class is declared.
//!
//! The object answers only calls at the host [`APP_DATA_INTERNAL`], which
//! a clax's object makes and the Worker never forwards (it answers any
//! request for `/_internal/` with 404, whatever its host, and binds no
//! route to `APP_DATA`):
//!
//! - `POST /_internal/app-data`: the body is an `AppDataOp` as JSON, the
//!   answer (200) its `AppDataReply`, as an older build sent them; a
//!   failure is the reply's `Error`. Only `Import` makes the store: any
//!   other operation on an object that holds none answers `NotFound`.
//!   Once the object was handed over it refuses every operation
//!   ([`LegacyDocs::apply`]).
//! - `POST /_internal/app-data/hand-over?from=<chunk>`: seals the object,
//!   in the same turn as it reads, and answers its store's file from that
//!   chunk (`crate::app_docs::WireHandOver`, at most
//!   `crate::app_docs::HAND_OVER_BYTES` of it).
//! - `POST /_internal/app-data/release`: deletes the store's file of an
//!   object handed over, keeping its seal (one row).
//! - `POST /_internal/app-data/probe`: `{sealed, store}`, read without a
//!   write (the test route `GET /_worker/app-data`).
//! - `POST /_internal/app-data/erase`: deletes everything the object keeps
//!   (`deleteAll`), for an artifact that was deleted.
//!
//! The store's file is named by the object's ID, so the objects an isolate
//! holds at once never share one in the VFS's registry.
//!
//! Deleting the class later: once every instance's pass reports every
//! clax's documents moved (`GET /_worker/app-data` answers `pass_done`,
//! and the log says "every clax's documents are in its own object"), a
//! deploy removes the `APP_DATA` binding and this class and adds a
//! migration `{"tag": "v7", "deleted_classes": ["AppDataDo"]}` to
//! `wrangler.jsonc`, which deletes every object's seal with it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use clax_core::{ArtifactId, CoreError};
use clax_do_vfs::PageStore;
use clax_store::app_data::{AppDataOp, AppDataReply, WireError};
use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

use crate::app_docs::{HAND_OVER_BYTES, HandOver, MakePages, Mark, Opened, WireHandOver};
use crate::store::DoPageStore;

/// The Durable Object binding of the artifact stores (`wrangler.jsonc`).
pub const APP_DATA_BINDING: &str = "APP_DATA";
/// The host of calls to an artifact store's object (see the module docs).
pub const APP_DATA_INTERNAL: &str = "app-data.internal";
/// The path of an operation.
const CALL_PATH: &str = "/_internal/app-data";
/// The path of an erase.
const ERASE_PATH: &str = "/_internal/app-data/erase";
/// The path of a hand-over.
const HAND_OVER_PATH: &str = "/_internal/app-data/hand-over";
/// The path of a release.
const RELEASE_PATH: &str = "/_internal/app-data/release";
/// The path of a probe.
const PROBE_PATH: &str = "/_internal/app-data/probe";
/// The object's storage key that it was handed over.
const SEALED_KEY: &str = "handed_over";

/// What an object handed over answers an operation.
pub(crate) const HANDED_OVER: &str = "this artifact's documents moved to its own object";

/// One artifact's store as it was kept before the move, and its side of
/// the hand-over (see the module docs).
pub(crate) struct LegacyDocs {
    file: String,
    make_pages: MakePages,
    pages: RefCell<Option<Rc<dyn PageStore>>>,
    seal: Box<dyn Mark>,
    sealed: Cell<bool>,
    opened: RefCell<Option<Rc<Opened>>>,
}

impl LegacyDocs {
    pub(crate) fn new(file: String, make_pages: MakePages, seal: Box<dyn Mark>) -> LegacyDocs {
        LegacyDocs {
            file,
            make_pages,
            pages: RefCell::new(None),
            seal,
            sealed: Cell::new(false),
            opened: RefCell::new(None),
        }
    }

    fn pages(&self) -> std::result::Result<Rc<dyn PageStore>, String> {
        if let Some(p) = self.pages.borrow().as_ref() {
            return Ok(p.clone());
        }
        let p = (self.make_pages)()?;
        *self.pages.borrow_mut() = Some(p.clone());
        Ok(p)
    }

    /// Whether the object was handed over.
    pub(crate) fn is_sealed(&self) -> std::result::Result<bool, String> {
        if !self.sealed.get() && self.seal.get()?.is_some() {
            self.sealed.set(true);
        }
        Ok(self.sealed.get())
    }

    /// `op` on the store: [`AppDataReply::Error`] for a failure, `NotFound`
    /// when the object holds no store and `op` is not an import, and
    /// [`HANDED_OVER`] once the object was handed over, whatever `op`.
    pub(crate) fn apply(&self, op: AppDataOp) -> AppDataReply {
        let refused = |e: CoreError| AppDataReply::Error(WireError::from(&e));
        match self.is_sealed() {
            Ok(false) => {}
            Ok(true) => return refused(CoreError::Io(std::io::Error::other(HANDED_OVER))),
            Err(e) => return refused(CoreError::Io(std::io::Error::other(e))),
        }
        let create = matches!(op, AppDataOp::Import { .. });
        match self.store(create) {
            Ok(Some(o)) => o.data.apply(op),
            Ok(None) => refused(CoreError::NotFound),
            Err(e) => refused(e),
        }
    }

    fn store(&self, create: bool) -> std::result::Result<Option<Rc<Opened>>, CoreError> {
        if let Some(o) = self.opened.borrow().as_ref() {
            return Ok(Some(o.clone()));
        }
        let pages = self
            .pages()
            .map_err(|e| CoreError::Io(std::io::Error::other(e)))?;
        let Some(o) = crate::app_docs::open_store(pages, &self.file, create)? else {
            return Ok(None);
        };
        let o = Rc::new(o);
        *self.opened.borrow_mut() = Some(o.clone());
        Ok(Some(o))
    }

    /// Seals the object, then answers its file's batch from chunk `from`
    /// (at most `max_bytes` of chunks), all in one synchronous call: no
    /// operation runs between the two.
    pub(crate) fn hand_over(
        &self,
        from: u64,
        max_bytes: usize,
    ) -> std::result::Result<HandOver, String> {
        if !self.is_sealed()? {
            self.seal.put("1")?;
            self.sealed.set(true);
        }
        // Its connection goes: nothing writes the file again.
        self.opened.borrow_mut().take();
        crate::app_docs::hand_over_from(&*self.pages()?, &self.file, from, max_bytes)
    }

    /// Deletes the store's file of an object handed over; the seal stays.
    pub(crate) fn release(&self) -> std::result::Result<(), String> {
        if !self.is_sealed()? {
            return Err("an object not handed over keeps its file".into());
        }
        self.opened.borrow_mut().take();
        self.pages()?.delete(&self.file)
    }

    /// Forgets what the object holds in memory, before its storage goes.
    pub(crate) fn forget_memory(&self) {
        self.opened.borrow_mut().take();
        self.pages.borrow_mut().take();
        self.sealed.set(false);
    }
}

/// The seal of an [`AppDataDo`], in its own key-value rows.
struct KvMark {
    sql: worker::SqlStorage,
    key: &'static str,
}

impl Mark for KvMark {
    fn get(&self) -> std::result::Result<Option<String>, String> {
        crate::instance::kv_peek(&self.sql, self.key).map_err(|e| e.to_string())
    }

    fn put(&self, value: &str) -> std::result::Result<(), String> {
        crate::instance::kv_put(&self.sql, self.key, value).map_err(|e| e.to_string())
    }
}

/// A mark kept in `state`'s own key-value rows, under `key`.
pub(crate) fn kv_mark(state: &State, key: &'static str) -> Box<dyn Mark> {
    Box::new(KvMark {
        sql: state.storage().sql(),
        key,
    })
}

/// What makes `state`'s page store, at its first use.
pub(crate) fn do_pages(state: &State) -> MakePages {
    use wasm_bindgen::JsCast;
    // The state's own JavaScript object, from which a `State` is made again
    // at each use: neither is `Clone`.
    let raw: wasm_bindgen::JsValue = AsRef::<wasm_bindgen::JsValue>::as_ref(state.as_raw()).clone();
    Box::new(move || {
        let state = State::from(
            raw.clone()
                .unchecked_into::<worker::worker_sys::DurableObjectState>(),
        );
        DoPageStore::new(state.storage())
            .map(|p| Rc::new(p) as Rc<dyn PageStore>)
            .map_err(|e| e.to_string())
    })
}

/// One artifact's store, as it was kept before the move (see the module
/// docs).
#[durable_object]
pub struct AppDataDo {
    state: State,
    docs: LegacyDocs,
}

impl AppDataDo {
    /// `{sealed, store}`, read without a write.
    fn probe(&self) -> Result<Response> {
        let sql = self.state.storage().sql();
        let sealed = crate::instance::kv_peek(&sql, SEALED_KEY)?.is_some();
        let has_files = sql
            .exec_raw(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_clax_vfs_files'",
                vec![],
            )?
            .raw()
            .next()
            .transpose()?
            .is_some();
        let store = has_files
            && sql
                .exec_raw(
                    "SELECT 1 FROM _clax_vfs_files WHERE file = ?",
                    vec![self.docs.file.as_str().into()],
                )?
                .raw()
                .next()
                .transpose()?
                .is_some();
        Response::from_json(&serde_json::json!({ "sealed": sealed, "store": store }))
    }
}

impl DurableObject for AppDataDo {
    fn new(state: State, _env: Env) -> Self {
        crate::log::init();
        let file = format!("app-{}.db", state.id());
        let docs = LegacyDocs::new(file, do_pages(&state), kv_mark(&state, SEALED_KEY));
        AppDataDo { state, docs }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let url = req.url()?;
        if url.host_str() != Some(APP_DATA_INTERNAL) || req.method() != worker::Method::Post {
            return Response::error("Not found", 404);
        }
        match url.path() {
            CALL_PATH => {
                let op: AppDataOp = match req.json().await {
                    Ok(op) => op,
                    Err(e) => return Response::error(format!("{e}"), 400),
                };
                Response::from_json(&self.docs.apply(op))
            }
            HAND_OVER_PATH => {
                let from = url
                    .query_pairs()
                    .find(|(k, _)| k == "from")
                    .and_then(|(_, v)| v.parse::<u64>().ok())
                    .unwrap_or(0);
                match self.docs.hand_over(from, HAND_OVER_BYTES) {
                    Ok(h) => Response::from_json(&WireHandOver::from(&h)),
                    Err(e) => Response::error(e, 500),
                }
            }
            RELEASE_PATH => match self.docs.release() {
                Ok(()) => Response::ok("released"),
                Err(e) => Response::error(e, 500),
            },
            PROBE_PATH => self.probe(),
            ERASE_PATH => {
                // The connection and its file go before the storage does.
                self.docs.forget_memory();
                self.state.storage().delete_all().await?;
                Response::ok("erased")
            }
            _ => Response::error("Not found", 404),
        }
    }
}

/// The old objects of the claxen's documents, as a clax's object moves
/// its own from there (`crate::app_docs::ObjectDocs`): each artifact's
/// [`AppDataDo`], by `get_by_name(<artifact ID>)`.
pub(crate) struct WorkerOldDocs {
    env: Env,
}

impl WorkerOldDocs {
    pub(crate) fn new(env: Env) -> WorkerOldDocs {
        WorkerOldDocs { env }
    }

    /// POSTs to `path` on `aid`'s object; the answer when it is 200.
    async fn post(&self, aid: &ArtifactId, path: &str) -> Result<Response> {
        let stub = self
            .env
            .durable_object(APP_DATA_BINDING)?
            .get_by_name(aid.as_str())?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post);
        let req = Request::new_with_init(&format!("http://{APP_DATA_INTERNAL}{path}"), &init)?;
        let mut res = stub.fetch_with_request(req).await?;
        if res.status_code() != 200 {
            let text = res.text().await.unwrap_or_default();
            return Err(worker::Error::RustError(format!(
                "the old documents object of {aid} answered {path} with {}: {text}",
                res.status_code()
            )));
        }
        Ok(res)
    }

    /// `{sealed, store}` of `aid`'s object (the test route).
    pub(crate) async fn probe(&self, aid: &ArtifactId) -> Result<serde_json::Value> {
        let mut res = self.post(aid, PROBE_PATH).await?;
        res.json().await
    }
}

#[async_trait::async_trait(?Send)]
impl crate::app_docs::OldDocs for WorkerOldDocs {
    async fn hand_over(
        &self,
        aid: &ArtifactId,
        from: u64,
    ) -> std::result::Result<HandOver, String> {
        let mut res = self
            .post(aid, &format!("{HAND_OVER_PATH}?from={from}"))
            .await
            .map_err(|e| e.to_string())?;
        let wire: WireHandOver = res.json().await.map_err(|e| e.to_string())?;
        HandOver::try_from(wire)
    }

    async fn release(&self, aid: &ArtifactId) -> std::result::Result<(), String> {
        self.post(aid, RELEASE_PATH)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    async fn erase(&self, aid: &ArtifactId) -> std::result::Result<(), String> {
        self.post(aid, ERASE_PATH)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }
}
