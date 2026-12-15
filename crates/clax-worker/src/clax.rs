//! Each clax's own server (`CLAX_PER_CLAX` = `1`): [`ClaxDo`], a
//! SQLite-backed Durable Object named by its artifact's ID (`CLAX_DO`,
//! `get_by_name(<artifact ID>)`), runs the same server as the instance
//! (`crate::instance::Instance::build` in its clax role) over a database
//! of its own, and serves that artifact's site host alone
//! (`<artifact ID>.<site domain>`, which the Worker sends it). The
//! instance's store stays the system of record: [`WorkerSites`], the
//! instance's `SiteHost`, hands the object a copy of the rows its site
//! reads (`clax_http::site_host`), for every artifact, at its creation and
//! at each change, and for the artifacts made before in a pass from the
//! instance's alarm.
//!
//! # Before a copy
//!
//! An object that never took a copy (or whose storage was erased) builds
//! no server, opens no database and writes nothing to its storage: it
//! answers every outside request at once, without calling the instance
//! ([`no_copy`]): `GET /_clax/healthz` 200, and anything else 404 once
//! `CLAX_PER_CLAX_BACKFILLED` is `1` (every artifact has its copy, so one
//! with none does not exist), else 503 `not_ready` with `Retry-After`
//! (the pass may not have reached it yet). An operator turns
//! `CLAX_PER_CLAX` on, waits until the instance says a pass sent every
//! artifact (`GET /_diag/per-clax`, `complete_at`), then sets
//! `CLAX_PER_CLAX_BACKFILLED` to `1`; turning `CLAX_PER_CLAX` off again
//! needs `CLAX_PER_CLAX_BACKFILLED` set back to `0` with it, and the
//! instance then forgets its passes, so turning it on again starts over.
//!
//! # Calls
//!
//! The object takes outside requests only for its own artifact's site host:
//! any other host is 404, as is every request once its storage was erased.
//! It answers internal calls only at the host [`CLAX_INTERNAL`], which the
//! instance's object makes and the Worker refuses from outside (it answers
//! any request for `/_internal/`, or naming that host, with 404):
//!
//! - `POST /_internal/clax/copy`: the body is a `SiteCopy` as JSON
//!   (`clax_http::site_host::take_in`): 204 once it is taken in, 409 for
//!   another artifact's than the one the object holds, 400 for a body that
//!   is no copy, 500 for a copy that is not taken in. The copy carries the
//!   keys the instance's site visitors are known by, never the owner's
//!   token: the object keeps them ([`VISITOR_KEYS_KEY`]), so its visitor
//!   secrets and IDs are the instance's, and serves with a token of its
//!   own ([`OWN_TOKEN_KEY`], made at its first copy, never sent anywhere),
//!   which is what its site API acts as the owner with for an owner's
//!   site session. A first copy, or one whose keys differ from those the
//!   server was built with, builds the server again over the same
//!   database.
//! - `POST /_internal/clax/erase`: deletes everything the object keeps
//!   (`deleteAll`), for an artifact that was deleted; it answers 404 from
//!   then on.
//!
//! With `CLAX_TEST_ROUTES` = `1`, `GET /_worker/clax-storage[?needle=…]`
//! on its site host answers what the object keeps, read without a write
//! or a server: `{tables, built, holds}`, its storage's tables, whether
//! it built its server, and whether any value in them holds `needle`.
//!
//! In its clax role the server runs no ClaxBot driver, no price catalog
//! refresh, no quickstart seeding, no session reaper or grant sweep and no
//! git remotes, and its alarm covers only what its own state needs
//! (`AppState::next_sweep_in`, read from memory): a plain `GET` makes no
//! storage write and reads nothing beyond what its route reads.

use clax_core::{ArtifactId, CoreError};
use clax_http::site_host::{SiteCopy, SiteHost};
use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

use crate::instance::{Host, Instance, Role};

/// The Durable Object binding of the claxen's own servers (`wrangler.jsonc`).
pub const CLAX_BINDING: &str = "CLAX_DO";
/// The host of calls to a clax's object (see the module docs).
pub const CLAX_INTERNAL: &str = "clax.internal";
/// The path of a copy.
const COPY_PATH: &str = "/_internal/clax/copy";
/// The path of an erase.
const ERASE_PATH: &str = "/_internal/clax/erase";
/// The object's storage key of the keys the instance's site visitors are
/// known by (`clax_http::site_access::VisitorKeys`, as JSON).
pub(crate) const VISITOR_KEYS_KEY: &str = "visitor_keys";
/// The object's storage key of the token its own server serves with: made
/// by the object at its first copy, never the owner's, never sent.
pub(crate) const OWN_TOKEN_KEY: &str = "own_token";
/// The object's storage key of its artifact's ID.
pub(crate) const ARTIFACT_KEY: &str = "artifact";
/// Why an object has no server: it holds no copy.
pub(crate) const NO_COPY: &str = "no copy";
/// The test route of what the object keeps (see the module docs).
const STORAGE_PATH: &str = "/_worker/clax-storage";
/// How long a client waits before asking again a site whose object holds
/// no copy before the pass over every artifact completed.
const NOT_READY_RETRY_S: u32 = 30;

/// What an object with no copy answers an outside request for `path`
/// (see the module docs): the status, its body, and the `Retry-After` it
/// carries, if any. `backfilled`: `CLAX_PER_CLAX_BACKFILLED` is `1`.
pub(crate) fn no_copy(path: &str, backfilled: bool) -> (u16, serde_json::Value, Option<u32>) {
    if path == "/_clax/healthz" {
        return (
            200,
            serde_json::json!({"version": clax_server::VERSION}),
            None,
        );
    }
    if backfilled {
        return (
            404,
            serde_json::json!({"error": {"code": "not_found", "message": "not found"}}),
            None,
        );
    }
    (
        503,
        serde_json::json!({"error": {
            "code": "not_ready",
            "message": "this site is not served here yet; try again shortly",
        }}),
        Some(NOT_READY_RETRY_S),
    )
}

/// One clax's own server (see the module docs).
#[durable_object]
pub struct ClaxDo {
    host: Host,
}

impl DurableObject for ClaxDo {
    fn new(state: State, env: Env) -> Self {
        ClaxDo {
            host: Host::new(Role::Clax, state, env),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        self.host.fetch(req).await
    }

    async fn websocket_message(
        &self,
        ws: worker::WebSocket,
        message: worker::WebSocketIncomingMessage,
    ) -> Result<()> {
        self.host.websocket_message(ws, message).await
    }

    async fn websocket_close(
        &self,
        ws: worker::WebSocket,
        code: usize,
        reason: String,
        clean: bool,
    ) -> Result<()> {
        self.host.websocket_close(ws, code, reason, clean).await
    }

    async fn websocket_error(&self, ws: worker::WebSocket, error: worker::Error) -> Result<()> {
        self.host.websocket_error(ws, error).await
    }

    async fn alarm(&self) -> Result<Response> {
        self.host.alarm().await
    }
}

impl Host {
    /// A request to a clax's object (see the module docs).
    pub(crate) async fn serve_clax(&self, mut req: Request) -> Result<Response> {
        if self.erased.get() {
            return Response::error("Not found", 404);
        }
        let url = req.url()?;
        if url.host_str() == Some(CLAX_INTERNAL) {
            if req.method() != worker::Method::Post {
                return Response::error("Not found", 404);
            }
            return match url.path() {
                COPY_PATH => {
                    let copy: SiteCopy = match req.json().await {
                        Ok(c) => c,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.take_copy(copy).await
                }
                ERASE_PATH => self.erase().await,
                _ => Response::error("Not found", 404),
            };
        }
        let test_routes = crate::instance::var(&self.env, "CLAX_TEST_ROUTES") == "1";
        if test_routes && url.path() == STORAGE_PATH {
            return self.storage_probe(&url);
        }
        if self.artifact.borrow().is_none() {
            let backfilled = crate::instance::var(&self.env, "CLAX_PER_CLAX_BACKFILLED") == "1";
            let (status, body, retry) = no_copy(url.path(), backfilled);
            let headers = worker::Headers::new();
            headers.set("cache-control", "no-store")?;
            if let Some(r) = retry {
                headers.set("retry-after", &r.to_string())?;
            }
            return Ok(Response::from_json(&body)?
                .with_status(status)
                .with_headers(headers));
        }
        // Outside requests: its own artifact's site host alone.
        let host = req.headers().get("host")?.unwrap_or_default();
        let own = {
            let inst = self.instance();
            let target = inst
                .as_ref()
                .ok()
                .and_then(|i| i.app.sites().target(&host))
                .map(|t| t.artifact.as_str().to_string());
            match (target, self.artifact.borrow().as_deref()) {
                (Some(t), Some(a)) => t == a,
                _ => false,
            }
        };
        if !own {
            return Response::error("Not found", 404);
        }
        self.serve_site(req).await
    }

    /// Takes `copy` in, building the server anew first when the copy is
    /// the first or carries another token.
    async fn take_copy(&self, copy: SiteCopy) -> Result<Response> {
        let held = self.artifact.borrow().clone();
        if held.as_deref().is_some_and(|a| a != copy.artifact) {
            return Response::error("another artifact's copy", 409);
        }
        if ArtifactId::parse(&copy.artifact).is_err() {
            return Response::error("not an artifact ID", 400);
        }
        let keys = serde_json::to_string(&copy.keys).map_err(worker::Error::from)?;
        if crate::instance::kv_get(&self.state, OWN_TOKEN_KEY)?.is_none() {
            let own = crate::instance::random_hex(32)?;
            crate::instance::kv_put(&self.state, OWN_TOKEN_KEY, &own)?;
        }
        if held.is_none() {
            crate::instance::kv_put(&self.state, ARTIFACT_KEY, &copy.artifact)?;
            *self.artifact.borrow_mut() = Some(copy.artifact.clone());
        }
        let built_with = self
            .inner
            .borrow()
            .as_ref()
            .ok()
            .map(|i| i.app.site_keys.as_ref() == Some(&copy.keys));
        if built_with != Some(true) {
            crate::instance::kv_put(&self.state, VISITOR_KEYS_KEY, &keys)?;
            self.rebuild().map_err(worker::Error::RustError)?;
        }
        let inst = self.instance().map_err(worker::Error::RustError)?;
        let taken = clax_http::site_host::take_in(&inst.app, copy).await;
        // The server's own room sockets check again what the copy changed.
        inst.settle().await;
        self.schedule(&inst).await;
        match taken {
            Ok(()) => Ok(Response::empty()?.with_status(204)),
            Err(e) => Response::error(format!("the copy was not taken in: {e}"), 500),
        }
    }

    /// Builds the server again over the same database: what a wake does,
    /// keeping the sockets (none before a first copy).
    fn rebuild(&self) -> std::result::Result<(), String> {
        let old = self.inner.replace(Err("rebuilding".into()));
        if let Ok(old) = old {
            old.let_go_of_sockets();
        }
        let fresh = Instance::build(self.role, &self.state, &self.env, &self.content)
            .map_err(|e| e.to_string())?;
        let _ = self.inner.replace(Ok(fresh));
        self.revived.set(false);
        Ok(())
    }

    /// `GET /_worker/clax-storage` (see the module docs), read with no
    /// write: the storage's tables (the platform's own aside, and the
    /// local emulator's, which keeps the name an object was reached by
    /// under `wrangler dev`), whether the
    /// server was built, and whether any value holds the `needle` query
    /// parameter.
    fn storage_probe(&self, url: &worker::Url) -> Result<Response> {
        let needle = url
            .query_pairs()
            .find(|(k, _)| k == "needle")
            .map(|(_, v)| v.into_owned())
            .filter(|n| !n.is_empty());
        let sql = self.state.storage().sql();
        let mut tables = Vec::new();
        for row in sql
            .exec_raw(
                "SELECT name FROM sqlite_master WHERE type = 'table'
                   AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\'
                   AND name NOT LIKE '\\_\\_miniflare\\_%' ESCAPE '\\'
                 ORDER BY name",
                vec![],
            )?
            .raw()
        {
            if let [worker::SqlStorageValue::String(t)] = row?.as_slice() {
                tables.push(t.clone());
            }
        }
        let mut holds = false;
        if let Some(n) = &needle {
            for t in &tables {
                let q = format!("SELECT * FROM \"{}\"", t.replace('"', "\"\""));
                for row in sql.exec_raw(&q, vec![])?.raw() {
                    holds |= row?.iter().any(|v| match v {
                        worker::SqlStorageValue::String(s) => s.contains(n.as_str()),
                        worker::SqlStorageValue::Blob(b) => {
                            b.windows(n.len()).any(|w| w == n.as_bytes())
                        }
                        _ => false,
                    });
                }
            }
        }
        Response::from_json(&serde_json::json!({
            "tables": tables,
            "built": self.inner.borrow().is_ok(),
            "holds": holds,
        }))
    }

    /// Deletes everything the object keeps; it answers 404 from then on.
    async fn erase(&self) -> Result<Response> {
        self.erased.set(true);
        // The server and its connection go before the storage does.
        let _ = self.inner.replace(Err("erased".into()));
        self.state.storage().delete_all().await?;
        Response::ok("erased")
    }
}

/// The Worker's claxen's own servers: each artifact's [`ClaxDo`], reached
/// from the instance's object by `get_by_name(<artifact ID>)`.
pub struct WorkerSites {
    env: worker::send::SendWrapper<Env>,
}

impl WorkerSites {
    pub fn new(env: Env) -> WorkerSites {
        WorkerSites {
            env: worker::send::SendWrapper(env),
        }
    }

    /// POSTs `body` to `path` on `aid`'s object; `Ok` when it answers 2xx.
    async fn post(&self, aid: &ArtifactId, path: &str, body: String) -> Result<()> {
        let stub = self
            .env
            .0
            .durable_object(CLAX_BINDING)?
            .get_by_name(aid.as_str())?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = Request::new_with_init(&format!("http://{CLAX_INTERNAL}{path}"), &init)?;
        let mut res = stub.fetch_with_request(req).await?;
        if !(200..300).contains(&res.status_code()) {
            let text = res.text().await.unwrap_or_default();
            return Err(worker::Error::RustError(format!(
                "the own server of {aid} answered {}: {text}",
                res.status_code()
            )));
        }
        Ok(())
    }
}

fn io(e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(std::io::Error::other(e.to_string()))
}

/// The calls hold the runtime's objects, which are not `Send`; a Worker
/// runs on one thread, so [`worker::send::SendFuture`] meets the trait's
/// bound natively (for the crate's native build) as on wasm32.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SiteHost for WorkerSites {
    fn served_here(&self) -> bool {
        false
    }

    async fn send(&self, aid: &ArtifactId, copy: SiteCopy) -> clax_core::Result<()> {
        let body = serde_json::to_string(&copy).map_err(io)?;
        worker::send::SendFuture::new(
            async move { self.post(aid, COPY_PATH, body).await.map_err(io) },
        )
        .await
    }

    async fn erase(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        worker::send::SendFuture::new(async move {
            self.post(aid, ERASE_PATH, String::new()).await.map_err(io)
        })
        .await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn an_object_with_no_copy_answers_by_whether_every_artifact_was_sent() {
        for backfilled in [false, true] {
            let (status, body, retry) = no_copy("/_clax/healthz", backfilled);
            assert_eq!((status, retry), (200, None));
            assert_eq!(body["version"], clax_server::VERSION);
        }
        let (status, body, retry) = no_copy("/", true);
        assert_eq!((status, retry), (404, None), "it does not exist");
        assert_eq!(body["error"]["code"], "not_found");
        let (status, body, retry) = no_copy("/_clax/session/start", false);
        assert_eq!(
            (status, retry),
            (503, Some(NOT_READY_RETRY_S)),
            "the pass may not have reached it"
        );
        assert_eq!(body["error"]["code"], "not_ready");
    }
}
