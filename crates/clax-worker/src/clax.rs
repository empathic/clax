//! Each clax's own server (`CLAX_PER_CLAX` = `1`): [`ClaxDo`], a
//! SQLite-backed Durable Object named by its artifact's ID (`CLAX_DO`,
//! `get_by_name(<artifact ID>)`), runs the same server as the instance
//! (`crate::instance::Instance::build` in its clax role) over a database
//! of its own, and serves that artifact's site host alone
//! (`<artifact ID>.<site domain>`, which the Worker sends it). The
//! instance's store stays the system of record: [`WorkerSites`], the
//! instance's `SiteHost`, hands the object a copy of the rows its site
//! reads (`clax_http::site_host`).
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
//!   instance's owner token, which the object keeps in its storage
//!   ([`TOKEN_KEY`]) and serves with: the site's visitor IDs and the
//!   owner's bearer are the instance's. A first copy, or one whose token
//!   differs from the one the server was built with, builds the server
//!   again over the same database.
//! - `POST /_internal/clax/erase`: deletes everything the object keeps
//!   (`deleteAll`), for an artifact that was deleted; it answers 404 from
//!   then on.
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
/// The object's storage key of the instance's owner token.
pub(crate) const TOKEN_KEY: &str = "token";
/// The object's storage key of its artifact's ID.
pub(crate) const ARTIFACT_KEY: &str = "artifact";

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
                // Before its first copy it holds no artifact: it answers only
                // what needs none (a frame's `/_clax/session/start`), and
                // 404 for the rest, as a site host of a missing artifact is.
                (Some(_), None) => true,
                (None, _) => false,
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
        let token_changed = !self.instance().is_ok_and(|i| i.app.token == copy.token);
        if held.is_none() {
            crate::instance::kv_put(&self.state, ARTIFACT_KEY, &copy.artifact)?;
            *self.artifact.borrow_mut() = Some(copy.artifact.clone());
        }
        if token_changed {
            crate::instance::kv_put(&self.state, TOKEN_KEY, &copy.token)?;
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
