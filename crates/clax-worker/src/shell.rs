//! Each clax's shell object (the access design of 2026-12-17, "Access
//! lives with the clax"): [`ClaxShellDo`], a SQLite-backed Durable Object
//! named by the clax's artifact ID (`CLAX_SHELL`, `get_by_name(<artifact
//! ID>)`), keeps the clax's access record and what it keeps beside it
//! (`clax_store::shell_access::ShellAccess::open_on`) in its own storage
//! through the VFS ([`DoPageStore`]), and [`WorkerAccess`] is the
//! instance's `AccessHost` over it, which the instance wraps in
//! `MovingAccess` as the daemon wraps its files.
//!
//! The object also runs a server of the clax's own in the shell role
//! (`crate::instance::Role::Shell`, `crate::clax`'s The shell object), over
//! a copy of the clax's rows the instance sends it as it sends the clax's
//! artifact object: it answers a browser's requests of the clax's live
//! side and reads that carry the instance's ticket for the browser's
//! session (`clax_http::shell_gate`), which the Worker sends it. That
//! server's access host is the object's store, in process
//! ([`OwnAccess`]); after a change that raised the generation or ended a
//! session, the streams and sockets it holds of sessions that no longer
//! read the clax end (`clax_http::shell_gate::end_lost`). The two share
//! the object's storage (each its own database file) and its one alarm.
//!
//! The store answers calls at the host [`CLAX_SHELL_INTERNAL`], which
//! the instance's object makes and the Worker never forwards (it answers
//! any request for `/_internal/` with 404, whatever its host):
//!
//! - `POST /_internal/clax-shell`: the body is an `AccessOp` as JSON, the
//!   answer (200) its `AccessReply`; 404 when the object holds no store
//!   and the operation is not an import, 400 for a body that is no
//!   operation, 500 for another failure.
//! - `POST /_internal/clax-shell/erase`: deletes the store and what it
//!   keeps beside it, for a clax that was deleted (its copy is erased by
//!   the instance's erase of the clax's copies, `crate::clax`).
//!
//! # What it owes
//!
//! While the instance has not confirmed the record's version (a change
//! whose answer was lost, or written by the instance before a crash), the
//! object's alarm, [`RESEND`] after the change (kept due in its storage,
//! [`resend_at`], which the server's alarm takes in), sends the record to the
//! instance (`POST /_internal/clax-shell/record` at
//! `crate::INSTANCE_INTERNAL`, `{artifact, replica}`), which takes only a
//! larger version, and confirms it on the instance's 200. A failure sets
//! the alarm again, [`RESEND`] doubled for each failure in a row (kept in
//! the object's storage, so an evicted object goes on from it), at most
//! `clax_http::clax_link::RETRY_MAX`, as a clax's outbox backs off. The
//! instance's 404 says the clax is gone: the object erases itself, as the
//! instance's erase would.
//!
//! What an operation owes its app object (the clax's artifact object,
//! `crate::clax`) is delivered before the operation answers
//! (`clax_http::access_host::deliver`), by [`WorkerApps`]: `POST
//! /_internal/clax/access` at `crate::clax::CLAX_INTERNAL`, the body the
//! clax's ID and the messages (`clax_core::access::messages::ToApp`) as
//! JSON, the answer the
//! app object's (`ToShell`), which this object takes and answers in turn,
//! never by a call back. What is not confirmed (a delivery that failed, an
//! app object that has not kept the generation) is delivered again from
//! the alarm, with the same backoff, until it is.
//!
//! The store's file is named by the object's ID, so the objects an isolate
//! holds at once never share one in the VFS's registry.
//!
//! # The clax's threads
//!
//! The object holds the clax's threads too, once the instance moved them
//! (`clax_store::thread_rows`, `clax_http::thread_host`): a third database
//! file of the object's storage, `threads-<object ID>.db`, a
//! `clax_store::Store` of its own ([`ShellCore::threads`]), apart from the
//! access store and from the server's copy, which the instance may send
//! again or erase at any time. [`WorkerThreads`] is the instance's
//! `ThreadHost` over it: `POST /_internal/clax-shell/threads` at
//! [`CLAX_SHELL_INTERNAL`], the body a `clax_http::thread_host::ThreadOp`
//! as JSON, the answer (200) its `ThreadReply`; 404 when the object holds
//! no thread store and the operation is not an import (the store is made
//! by the first import), 400 for a body that is no operation, 500 for
//! another failure. The object's own server reaches the same store in
//! process ([`OwnThreads`]), and answers a ticketed read of the clax's
//! threads from it; a clax whose threads have not moved there is moved
//! first, by asking the instance ([`THREADS_MOVE_PATH`]). An erase of the
//! access store (a deleted clax) erases the thread store with it.

use std::cell::RefCell;
use std::rc::Rc;

use clax_core::access::messages::{ToApp, ToShell};
use clax_core::{ArtifactId, CoreError};
use clax_do_vfs::PageStore;
use clax_http::access_host::{AccessHost, AccessOp, AccessReply, Applied, WireReplica};
use clax_http::app_access::AppLink;
use clax_http::thread_host::{ThreadHost, ThreadOp, ThreadReply};
use clax_store::shell_access::ShellAccess;
use clax_store::thread_calls::{HeldThreads, ThreadCall};
use clax_store::thread_rows::{ClaxOp, ThreadExport};
use std::sync::Arc;
use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

use crate::instance::{Host, Role};
use crate::store::DoPageStore;

/// The Durable Object binding of the shell objects (`wrangler.jsonc`).
pub const CLAX_SHELL_BINDING: &str = "CLAX_SHELL";
/// The host of calls to a shell object (see the module docs).
pub const CLAX_SHELL_INTERNAL: &str = "clax-shell.internal";
/// The path of an operation.
const CALL_PATH: &str = "/_internal/clax-shell";
/// The path of an erase.
const ERASE_PATH: &str = "/_internal/clax-shell/erase";
/// The path of an operation on the clax's thread store.
const THREADS_PATH: &str = "/_internal/clax-shell/threads";
/// The path at the instance a shell object asks to move its clax's
/// threads to it (`{artifact}`): 200 once they are there, 404 for a clax
/// the instance does not hold, 409 when the instance keeps them
/// (`threads_not_movable`), 503 for another failure.
pub const THREADS_MOVE_PATH: &str = "/_internal/clax-shell/threads-move";
/// The path at the instance a shell object tells that its thread store
/// wrote its clax's threads (`{artifact}`), for the instance to take the
/// store's outbox now: 200 once taken, 503 for a failure (what was not
/// taken waits for the instance's pass).
pub const THREADS_WROTE_PATH: &str = "/_internal/clax-shell/threads-wrote";
/// The path at the instance a shell object sends its record to.
pub const RECORD_PATH: &str = "/_internal/clax-shell/record";
/// The path at the instance a shell object's server asks to record a
/// session's first pass at its clax (rule 6; `clax_http::shell_gate`):
/// the body is `clax_http::access_notices::FirstPass`, the answer
/// `clax_http::access_notices::WireRecorded`.
pub const FIRST_PASS_PATH: &str = "/_internal/clax-shell/first-pass";
/// How long after a change that owes the instance its record the alarm
/// sends it: long enough for the change's own answer to be written and
/// confirmed first.
const RESEND: std::time::Duration = std::time::Duration::from_secs(30);

/// The storage key of the alarm's failures in a row.
const FAILURES_KEY: &str = "resend_failures";

/// How an alarm's send ended.
enum Owed {
    /// Taken, or nothing was owed.
    Done,
    /// The instance answered that the clax is gone.
    Gone,
}

/// The wait after `n` failures in a row: [`RESEND`] doubled `n - 1` times,
/// at most `RETRY_MAX`.
fn backoff(n: u32) -> std::time::Duration {
    let doubled = RESEND.saturating_mul(1u32 << n.saturating_sub(1).min(16));
    doubled.min(clax_http::clax_link::RETRY_MAX)
}

/// A record sent to the instance from the alarm.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sent {
    pub artifact: String,
    pub replica: WireReplica,
}

/// The store as one object holds it, open.
struct Opened {
    shell: ShellAccess,
    /// Dropped after `shell`'s connection: keeps the file in the VFS.
    _db: clax_do_vfs::Registered,
}

/// The storage key of when the store's sends are next due (milliseconds
/// since the epoch): the object's one alarm is shared with its server
/// (`crate::instance::Host::schedule`), which sets it no later.
const RESEND_AT_KEY: &str = "resend_at";

/// When shell object `state`'s access store's sends are next due
/// (milliseconds since the epoch), if any are.
pub(crate) fn resend_at(state: &State) -> Option<f64> {
    crate::instance::kv_peek(state, RESEND_AT_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
}

/// The clax's thread store as one object holds it, open.
pub(crate) struct OpenedThreads {
    pub(crate) store: Arc<clax_store::Store>,
    /// Dropped after `store`'s connection: keeps the file in the VFS.
    _db: clax_do_vfs::Registered,
}

/// A shell object's access store, and what it keeps beside it in the
/// object's storage (see the module docs).
pub(crate) struct ShellCore {
    state: State,
    env: Env,
    opened: RefCell<Option<Rc<Opened>>>,
    threads: RefCell<Option<Rc<OpenedThreads>>>,
}

fn io(e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(std::io::Error::other(e.to_string()))
}

thread_local! {
    /// Each shell object's store this isolate holds, by the object's ID:
    /// what its own server's [`OwnAccess`] reaches (a Worker isolate runs
    /// on one thread).
    static CORES: RefCell<std::collections::HashMap<String, std::rc::Weak<ShellCore>>> =
        RefCell::new(std::collections::HashMap::new());
}

impl ShellCore {
    fn file(&self) -> String {
        format!("shell-{}.db", self.state.id())
    }

    /// The store, opened now when it is not yet; `None` when the object
    /// holds none and `create` is false.
    fn store(&self, create: bool) -> clax_core::Result<Option<Rc<Opened>>> {
        if let Some(o) = self.opened.borrow().as_ref() {
            return Ok(Some(o.clone()));
        }
        let pages = Rc::new(DoPageStore::new(self.state.storage()).map_err(io)?);
        let file = self.file();
        if !create && pages.size(&file).map_err(io)?.is_none() {
            return Ok(None);
        }
        let (conn, db) = clax_do_vfs::open(&file, pages)?.into_parts();
        let opened = Rc::new(Opened {
            shell: ShellAccess::open_on(conn)?,
            _db: db,
        });
        *self.opened.borrow_mut() = Some(opened.clone());
        Ok(Some(opened))
    }

    fn threads_file(&self) -> String {
        format!("threads-{}.db", self.state.id())
    }

    /// The clax's thread store (see the module docs' The clax's threads),
    /// opened now when it is not yet; `None` when the object holds none
    /// and `create` is false.
    pub(crate) fn threads(&self, create: bool) -> clax_core::Result<Option<Rc<OpenedThreads>>> {
        if let Some(o) = self.threads.borrow().as_ref() {
            return Ok(Some(o.clone()));
        }
        let pages = Rc::new(DoPageStore::new(self.state.storage()).map_err(io)?);
        let file = self.threads_file();
        if !create && pages.size(&file).map_err(io)?.is_none() {
            return Ok(None);
        }
        let content = crate::instance::content_store(&self.env).map_err(io)?;
        let (conn, db) = clax_do_vfs::open(&file, pages)?.into_parts();
        let clock: Arc<dyn clax_core::working::Clock> = Arc::new(clax_core::working::SystemClock);
        let store =
            clax_store::Store::open_on(&clax_core::Home::at("/clax".into()), conn, clock, content)?;
        let opened = Rc::new(OpenedThreads {
            store: Arc::new(store),
            _db: db,
        });
        *self.threads.borrow_mut() = Some(opened.clone());
        Ok(Some(opened))
    }

    /// `op` on the clax `aid`'s thread store (see the module docs' The
    /// clax's threads); `NotFound` when the object holds none and `op` is
    /// not an import.
    pub(crate) async fn thread_op(
        &self,
        aid: &ArtifactId,
        op: ThreadOp,
    ) -> clax_core::Result<ThreadReply> {
        let create = matches!(op, ThreadOp::Import { .. });
        let opened = self.threads(create)?.ok_or(CoreError::NotFound)?;
        clax_http::thread_host::serve_async(opened.store.clone(), aid.clone(), op).await
    }

    /// `op` on the store, what it owes the app object delivered; `NotFound`
    /// when the object holds none and `op` is not an import. The seed of an
    /// import comes from the platform's random source
    /// (`crypto.getRandomValues`). With the reply, whether the change
    /// owed the app object anything: a generation raised or a session
    /// ended, after which the object's own server checks again the
    /// sessions it holds (`clax_http::shell_gate::end_lost`).
    async fn apply(&self, op: AccessOp) -> clax_core::Result<(AccessReply, bool)> {
        let create = matches!(op, AccessOp::Import { .. });
        let opened = self.store(create)?.ok_or(CoreError::NotFound)?;
        let applied = clax_http::access_host::apply(
            &opened.shell,
            op,
            clax_core::secret::random_bytes::<32>,
            now(),
        )?;
        let lost = !applied.app.is_empty();
        self.deliver(&opened, &applied).await;
        let reply = clax_http::access_host::finish(&opened.shell, applied)?;
        if reply.replica.is_some() || self.owes_app() {
            self.resend_in(RESEND, false).await;
        }
        Ok((reply, lost))
    }

    /// Delivers what `applied` owes the app object.
    async fn deliver(&self, opened: &Rc<Opened>, applied: &Applied) {
        let link = WorkerApps::new(self.env.clone());
        clax_http::access_host::deliver(&link, applied, |back| {
            let out = clax_http::access_host::take_from_app(&opened.shell, &back, now());
            std::future::ready(out)
        })
        .await;
    }

    /// Whether the store owes its app object anything.
    fn owes_app(&self) -> bool {
        matches!(self.store(false), Ok(Some(o)) if o.shell.owed().is_ok_and(|s| !s.to_app().is_empty()))
    }

    /// Whether the store owes the instance or its app object anything.
    fn owes(&self) -> bool {
        matches!(self.store(false), Ok(Some(o)) if o.shell.owed().is_ok_and(|s| s.instance.is_some() || !s.to_app().is_empty()))
    }

    /// Makes the sends due `wait` from now ([`RESEND_AT_KEY`]), and the
    /// object's alarm no later; unless `replace`, sends due sooner stay
    /// due then.
    async fn resend_in(&self, wait: std::time::Duration, replace: bool) {
        let at = worker::Date::now().as_millis() as f64 + wait.as_millis() as f64;
        if !replace && resend_at(&self.state).is_some_and(|due| due <= at) {
            return;
        }
        if let Err(e) = crate::instance::kv_put(&self.state, RESEND_AT_KEY, &at.to_string()) {
            worker::console_warn!("a shell object's sends were not kept due: {e}");
        }
        let storage = self.state.storage();
        match storage.get_alarm().await {
            Ok(Some(set)) if (set as f64) <= at => {}
            _ => {
                if let Err(e) = storage.set_alarm(wait).await {
                    worker::console_warn!("a shell object's alarm was not set: {e}");
                }
            }
        }
    }

    /// Forgets the store and what is kept beside it, the rest of the
    /// object's storage (its server's copy) untouched.
    fn erase(&self) -> clax_core::Result<()> {
        // The connections go before their files do.
        self.opened.borrow_mut().take();
        self.threads.borrow_mut().take();
        let pages = DoPageStore::new(self.state.storage()).map_err(io)?;
        pages.delete(&self.file()).map_err(io)?;
        pages.delete(&self.threads_file()).map_err(io)?;
        for key in [FAILURES_KEY, RESEND_AT_KEY] {
            crate::instance::kv_delete(&self.state, key).map_err(io)?;
        }
        Ok(())
    }

    /// Lets go of the open store, whose storage is about to be deleted
    /// whole (the clax's erase, `crate::clax`).
    fn let_go(&self) {
        self.opened.borrow_mut().take();
        self.threads.borrow_mut().take();
    }

    /// Sends the instance the record it has not confirmed, and confirms
    /// it on its answer.
    async fn send_owed(&self) -> std::result::Result<Owed, String> {
        let Some(opened) = self.store(false).map_err(|e| e.to_string())? else {
            return Ok(Owed::Done);
        };
        let applied = clax_http::access_host::apply(
            &opened.shell,
            AccessOp::Owed,
            clax_core::secret::random_bytes::<32>,
            now(),
        )
        .map_err(|e| e.to_string())?;
        self.deliver(&opened, &applied).await;
        let sends = opened.shell.owed().map_err(|e| e.to_string())?;
        let app_owed = || -> std::result::Result<Owed, String> {
            match sends.to_app().is_empty() {
                true => Ok(Owed::Done),
                false => Err("its app object has not confirmed what it is owed".into()),
            }
        };
        let Some(replica) = sends.instance.clone() else {
            return app_owed();
        };
        let body = serde_json::to_string(&Sent {
            artifact: replica.clax.clone(),
            replica: WireReplica::from(&replica),
        })
        .map_err(|e| e.to_string())?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = Request::new_with_init(
            &format!("http://{}{RECORD_PATH}", crate::INSTANCE_INTERNAL),
            &init,
        )
        .map_err(|e| e.to_string())?;
        let stub = crate::instance_stub(&self.env).map_err(|e| e.to_string())?;
        let mut res = stub
            .fetch_with_request(req)
            .await
            .map_err(|e| e.to_string())?;
        if res.status_code() == 404 {
            return Ok(Owed::Gone);
        }
        if res.status_code() != 200 {
            let text = res.text().await.unwrap_or_default();
            return Err(format!(
                "the instance answered {}: {text}",
                res.status_code()
            ));
        }
        // A store erased meanwhile has nothing to confirm.
        if let Some(opened) = self.store(false).map_err(|e| e.to_string())? {
            opened
                .shell
                .instance_confirms(replica.version)
                .map_err(|e| e.to_string())?;
        }
        app_owed()
    }

    /// The alarm's work for the store, when its sends are due (or owed
    /// with none kept due, as an object set its alarm before
    /// [`RESEND_AT_KEY`] was kept): `Gone` when the instance answered that
    /// the clax is gone.
    async fn alarm(&self) -> Result<Owed> {
        let due = match resend_at(&self.state) {
            Some(at) => at <= worker::Date::now().as_millis() as f64,
            None => self.owes(),
        };
        if !due {
            return Ok(Owed::Done);
        }
        let storage = self.state.storage();
        match self.send_owed().await {
            Ok(Owed::Done) => {
                storage.delete(FAILURES_KEY).await?;
                crate::instance::kv_delete(&self.state, RESEND_AT_KEY)?;
                // A change made while it sent owes its own send.
                if self.owes() {
                    self.resend_in(RESEND, true).await;
                }
                Ok(Owed::Done)
            }
            Ok(Owed::Gone) => Ok(Owed::Gone),
            Err(e) => {
                let n = storage.get::<u32>(FAILURES_KEY).await?.unwrap_or(0) + 1;
                storage.put(FAILURES_KEY, n).await?;
                let wait = backoff(n);
                worker::console_warn!(
                    "what a shell object owes did not reach the instance or its app object ({n} in a row, again in {}s): {e}",
                    wait.as_secs()
                );
                self.resend_in(wait, true).await;
                Ok(Owed::Done)
            }
        }
    }
}

/// One clax's shell object (see the module docs): its access store, and a
/// server of the clax's own in the shell role
/// (`crate::instance::Role::Shell`), over a copy of its rows the instance
/// sends it as it sends the clax's artifact object
/// (`crate::clax::WorkerSites`).
#[durable_object]
pub struct ClaxShellDo {
    core: Rc<ShellCore>,
    host: Host,
}

impl ClaxShellDo {
    /// The store's internal calls (see the module docs).
    async fn serve_store(&self, mut req: Request, url: &worker::Url) -> Result<Response> {
        if req.method() != worker::Method::Post {
            return Response::error("Not found", 404);
        }
        match url.path() {
            CALL_PATH => {
                // Read by serde_json, not the runtime's JSON: a u64 past
                // 2^53 (a generation, a key's ID) keeps every digit.
                let text = req.text().await?;
                let op: AccessOp = match serde_json::from_str(&text) {
                    Ok(op) => op,
                    Err(e) => return Response::error(format!("{e}"), 400),
                };
                match self.core.apply(op).await {
                    Ok((reply, lost)) => {
                        if lost {
                            self.end_lost().await;
                        }
                        Response::from_json(&reply)
                    }
                    Err(CoreError::NotFound) => Response::error("no record", 404),
                    Err(e) => Response::error(format!("{e}"), 500),
                }
            }
            THREADS_PATH => {
                let text = req.text().await?;
                let call: ThreadCallBody = match serde_json::from_str(&text) {
                    Ok(c) => c,
                    Err(e) => return Response::error(format!("{e}"), 400),
                };
                let Ok(aid) = ArtifactId::parse(&call.artifact) else {
                    return Response::error("not a clax", 400);
                };
                match self.core.thread_op(&aid, call.op).await {
                    Ok(reply) => Response::from_json(&reply),
                    Err(CoreError::NotFound) => Response::error("no thread store", 404),
                    Err(e) => Response::error(format!("{e}"), 500),
                }
            }
            ERASE_PATH => match self.core.erase() {
                Ok(()) => {
                    self.host.alarm.set(None);
                    Response::ok("erased")
                }
                Err(e) => Response::error(format!("{e}"), 500),
            },
            _ => Response::error("Not found", 404),
        }
    }

    /// After a change that took access away or ended a session: the
    /// streams and sockets the server holds of sessions that no longer
    /// read the clax end (`clax_http::shell_gate::end_lost`).
    async fn end_lost(&self) {
        let held = self.host.artifact.borrow().clone();
        let Some(aid) = held.and_then(|a| ArtifactId::parse(&a).ok()) else {
            return;
        };
        let Ok(inst) = self.host.instance() else {
            return;
        };
        if let Err(e) = clax_http::shell_gate::end_lost(&inst.app, &aid).await {
            worker::console_warn!("the sessions {aid}'s shell object holds were not checked: {e}");
        }
    }
}

impl DurableObject for ClaxShellDo {
    fn new(state: State, env: Env) -> Self {
        crate::log::init();
        let raw = state._inner();
        let core = Rc::new(ShellCore {
            // The same runtime object, for the store's own handle.
            state: State::from(wasm_bindgen::JsCast::unchecked_into::<
                worker::worker_sys::DurableObjectState,
            >(wasm_bindgen::JsValue::clone(&raw))),
            env: env.clone(),
            opened: RefCell::new(None),
            threads: RefCell::new(None),
        });
        CORES.with(|c| {
            let mut c = c.borrow_mut();
            c.retain(|_, w| w.strong_count() > 0);
            c.insert(core.state.id().to_string(), Rc::downgrade(&core));
        });
        ClaxShellDo {
            core,
            host: Host::new(Role::Shell, State::from(raw), env),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        let url = req.url()?;
        match url.host_str() {
            Some(CLAX_SHELL_INTERNAL) => return self.serve_store(req, &url).await,
            // The clax's erase deletes the object's storage whole.
            Some(crate::clax::CLAX_INTERNAL) if url.path() == crate::clax::ERASE_PATH => {
                self.core.let_go();
            }
            _ => {}
        }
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
        // The server's work, then the store's, which may set the alarm
        // again: the server's idea of it is read anew.
        let out = self.host.alarm().await;
        let gone = self.core.alarm().await;
        self.host.alarm.set(None);
        if let Ok(Owed::Gone) = gone {
            // The clax is gone: its store with it, as the instance's
            // erase would.
            if let Err(e) = self.core.erase() {
                worker::console_warn!("a shell object of a gone clax kept its store: {e}");
            }
        }
        gone?;
        out
    }
}

/// The access host of a shell object's own server
/// (`crate::instance::Role::Shell`): the object's store, in process.
pub(crate) struct OwnAccess(worker::send::SendWrapper<std::rc::Weak<ShellCore>>);

impl OwnAccess {
    /// The access host over shell object `state`'s store.
    pub(crate) fn of(state: &State, _env: &Env) -> Result<Arc<dyn AccessHost>> {
        let id = state.id().to_string();
        let core = CORES
            .with(|c| c.borrow().get(&id).cloned())
            .ok_or_else(|| worker::Error::RustError("a shell object holds no store".into()))?;
        Ok(Arc::new(OwnAccess(worker::send::SendWrapper(core))))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AccessHost for OwnAccess {
    async fn call(&self, _aid: &ArtifactId, op: AccessOp) -> clax_core::Result<AccessReply> {
        let core = self.0.0.upgrade().ok_or(CoreError::NotFound)?;
        worker::send::SendFuture::new(async move { core.apply(op).await.map(|(r, _)| r) }).await
    }

    async fn erase(&self, _aid: &ArtifactId) -> clax_core::Result<()> {
        let core = self.0.0.upgrade().ok_or(CoreError::NotFound)?;
        core.erase()
    }
}

/// An operation on a clax's thread store as the instance sends it.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ThreadCallBody {
    pub artifact: String,
    pub op: ThreadOp,
}

/// The thread host of a shell object's own server
/// (`crate::instance::Role::Shell`): the object's thread store, in
/// process, and the instance asked to move the clax's threads there when
/// it holds none yet ([`THREADS_MOVE_PATH`]).
pub(crate) struct OwnThreads {
    core: worker::send::SendWrapper<std::rc::Weak<ShellCore>>,
    env: worker::send::SendWrapper<Env>,
}

impl OwnThreads {
    /// The thread host over shell object `state`'s thread store.
    pub(crate) fn of(state: &State, env: &Env) -> Result<Arc<dyn ThreadHost>> {
        let id = state.id().to_string();
        let core = CORES
            .with(|c| c.borrow().get(&id).cloned())
            .ok_or_else(|| worker::Error::RustError("a shell object holds no store".into()))?;
        Ok(Arc::new(OwnThreads {
            core: worker::send::SendWrapper(core),
            env: worker::send::SendWrapper(env.clone()),
        }))
    }

    async fn op(&self, aid: &ArtifactId, op: ThreadOp) -> clax_core::Result<ThreadReply> {
        let core = self.core.0.upgrade().ok_or(CoreError::NotFound)?;
        let aid = aid.clone();
        worker::send::SendFuture::new(async move { core.thread_op(&aid, op).await }).await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ThreadHost for OwnThreads {
    fn held_here(&self) -> bool {
        false
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> clax_core::Result<()> {
        self.op(aid, ThreadOp::Import { rows }).await.map(drop)
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> clax_core::Result<i64> {
        self.op(aid, ThreadOp::FoldMark).await?.mark()
    }

    async fn fold(
        &self,
        aid: &ArtifactId,
        folds: Vec<clax_store::app_data::Fold>,
    ) -> clax_core::Result<i64> {
        self.op(aid, ThreadOp::Fold { folds }).await?.mark()
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> clax_core::Result<usize> {
        self.op(aid, ThreadOp::Hand { ops }).await?.applied()
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> clax_core::Result<Vec<ClaxOp>> {
        self.op(aid, ThreadOp::Outbox { limit }).await?.ops()
    }

    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> clax_core::Result<()> {
        self.op(aid, ThreadOp::OutboxTaken { seq }).await.map(drop)
    }

    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> clax_core::Result<HeldThreads> {
        self.op(aid, ThreadOp::Call { call }).await?.held()
    }

    async fn write(
        &self,
        aid: &ArtifactId,
        call: clax_store::thread_calls::ThreadWriteCall,
    ) -> clax_core::Result<clax_store::thread_calls::WriteDone> {
        self.op(
            aid,
            ThreadOp::Write {
                call: Box::new(call),
            },
        )
        .await?
        .written()
    }

    async fn carry(
        &self,
        aid: &ArtifactId,
        step: clax_store::thread_transfer::CarryStep,
    ) -> clax_core::Result<clax_store::thread_transfer::Carried> {
        self.op(aid, ThreadOp::Carry { step }).await?.carried()
    }

    async fn clip(&self, aid: &ArtifactId, tid: &str) -> clax_core::Result<Option<Vec<u8>>> {
        let op = ThreadOp::Clip {
            thread_id: tid.to_string(),
        };
        self.op(aid, op).await?.clip()
    }

    async fn holds(&self, aid: &ArtifactId) -> clax_core::Result<bool> {
        match self.op(aid, ThreadOp::Holds).await {
            Err(CoreError::NotFound) => Ok(false),
            other => other?.holds(),
        }
    }

    async fn wrote(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        let env = self.env.0.clone();
        worker::send::SendFuture::new(async move {
            let mut init = worker::RequestInit::new();
            init.with_method(worker::Method::Post)
                .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
            let req = Request::new_with_init(
                &format!("http://{}{THREADS_WROTE_PATH}", crate::INSTANCE_INTERNAL),
                &init,
            )
            .map_err(io)?;
            let res = crate::instance_stub(&env)
                .map_err(io)?
                .fetch_with_request(req)
                .await
                .map_err(io)?;
            match res.status_code() {
                200 => Ok(()),
                status => Err(io(format!(
                    "the instance answered {status} to take the outbox of {aid}"
                ))),
            }
        })
        .await
    }

    async fn ensure_moved(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        let env = self.env.0.clone();
        worker::send::SendFuture::new(async move {
            let mut init = worker::RequestInit::new();
            init.with_method(worker::Method::Post)
                .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
            let req = Request::new_with_init(
                &format!("http://{}{THREADS_MOVE_PATH}", crate::INSTANCE_INTERNAL),
                &init,
            )
            .map_err(io)?;
            let mut res = crate::instance_stub(&env)
                .map_err(io)?
                .fetch_with_request(req)
                .await
                .map_err(io)?;
            match res.status_code() {
                200 => Ok(()),
                404 => Err(CoreError::NotFound),
                409 => Err(CoreError::invalid(
                    "threads_not_movable",
                    res.text().await.unwrap_or_default(),
                )),
                status => Err(io(format!(
                    "the instance answered {status} to move the threads of {aid}"
                ))),
            }
        })
        .await
    }
}

/// The Worker's thread stores: each clax's [`ClaxShellDo`], reached from
/// the instance's object by `get_by_name(<artifact ID>)` (see the module
/// docs' The clax's threads).
pub struct WorkerThreads {
    shell: WorkerAccess,
}

impl WorkerThreads {
    pub fn new(env: Env) -> WorkerThreads {
        WorkerThreads {
            shell: WorkerAccess::new(env),
        }
    }

    async fn op(&self, aid: &ArtifactId, op: ThreadOp) -> clax_core::Result<ThreadReply> {
        let body = serde_json::to_string(&ThreadCallBody {
            artifact: aid.as_str().to_string(),
            op,
        })
        .map_err(io)?;
        worker::send::SendFuture::new(async move {
            let mut res = self.shell.post(aid, THREADS_PATH, body).await?;
            let text = res.text().await.map_err(io)?;
            serde_json::from_str::<ThreadReply>(&text).map_err(io)
        })
        .await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ThreadHost for WorkerThreads {
    fn held_here(&self) -> bool {
        false
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> clax_core::Result<()> {
        self.op(aid, ThreadOp::Import { rows }).await.map(drop)
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> clax_core::Result<i64> {
        self.op(aid, ThreadOp::FoldMark).await?.mark()
    }

    async fn fold(
        &self,
        aid: &ArtifactId,
        folds: Vec<clax_store::app_data::Fold>,
    ) -> clax_core::Result<i64> {
        self.op(aid, ThreadOp::Fold { folds }).await?.mark()
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> clax_core::Result<usize> {
        self.op(aid, ThreadOp::Hand { ops }).await?.applied()
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> clax_core::Result<Vec<ClaxOp>> {
        self.op(aid, ThreadOp::Outbox { limit }).await?.ops()
    }

    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> clax_core::Result<()> {
        self.op(aid, ThreadOp::OutboxTaken { seq }).await.map(drop)
    }

    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> clax_core::Result<HeldThreads> {
        self.op(aid, ThreadOp::Call { call }).await?.held()
    }

    async fn write(
        &self,
        aid: &ArtifactId,
        call: clax_store::thread_calls::ThreadWriteCall,
    ) -> clax_core::Result<clax_store::thread_calls::WriteDone> {
        self.op(
            aid,
            ThreadOp::Write {
                call: Box::new(call),
            },
        )
        .await?
        .written()
    }

    async fn carry(
        &self,
        aid: &ArtifactId,
        step: clax_store::thread_transfer::CarryStep,
    ) -> clax_core::Result<clax_store::thread_transfer::Carried> {
        self.op(aid, ThreadOp::Carry { step }).await?.carried()
    }

    async fn clip(&self, aid: &ArtifactId, tid: &str) -> clax_core::Result<Option<Vec<u8>>> {
        let op = ThreadOp::Clip {
            thread_id: tid.to_string(),
        };
        self.op(aid, op).await?.clip()
    }

    async fn holds(&self, aid: &ArtifactId) -> clax_core::Result<bool> {
        match self.op(aid, ThreadOp::Holds).await {
            Err(CoreError::NotFound) => Ok(false),
            other => other?.holds(),
        }
    }
}

/// The time, Unix seconds.
fn now() -> i64 {
    (worker::Date::now().as_millis() / 1000) as i64
}

/// The app objects, each clax's artifact object (`crate::clax`), as its
/// shell object reaches it (see the module docs).
pub struct WorkerApps {
    env: worker::send::SendWrapper<Env>,
}

impl WorkerApps {
    pub fn new(env: Env) -> WorkerApps {
        WorkerApps {
            env: worker::send::SendWrapper(env),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AppLink for WorkerApps {
    async fn deliver(&self, aid: &ArtifactId, msgs: Vec<ToApp>) -> clax_core::Result<Vec<ToShell>> {
        let body = serde_json::to_string(&crate::clax::AccessCall {
            artifact: aid.as_str().to_string(),
            messages: msgs,
        })
        .map_err(io)?;
        worker::send::SendFuture::new(async move {
            let stub = (self.env.0.durable_object(crate::clax::CLAX_BINDING))
                .and_then(|ns| ns.get_by_name(aid.as_str()))
                .map_err(io)?;
            let mut init = worker::RequestInit::new();
            init.with_method(worker::Method::Post)
                .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
            let url = format!(
                "http://{}{}",
                crate::clax::CLAX_INTERNAL,
                crate::clax::ACCESS_PATH
            );
            let req = Request::new_with_init(&url, &init).map_err(io)?;
            let mut res = stub.fetch_with_request(req).await.map_err(io)?;
            if res.status_code() != 200 {
                let text = res.text().await.unwrap_or_default();
                return Err(io(format!(
                    "the app object of {aid} answered {}: {text}",
                    res.status_code()
                )));
            }
            let text = res.text().await.map_err(io)?;
            serde_json::from_str::<Vec<ToShell>>(&text).map_err(io)
        })
        .await
    }
}

/// The Worker's access stores: each clax's [`ClaxShellDo`], reached from
/// the instance's object by `get_by_name(<artifact ID>)`.
pub struct WorkerAccess {
    env: worker::send::SendWrapper<Env>,
}

impl WorkerAccess {
    pub fn new(env: Env) -> WorkerAccess {
        WorkerAccess {
            env: worker::send::SendWrapper(env),
        }
    }

    /// POSTs `body` to `path` on `aid`'s object; the answer when it is
    /// 200, `NotFound` when it is 404.
    async fn post(
        &self,
        aid: &ArtifactId,
        path: &str,
        body: String,
    ) -> clax_core::Result<Response> {
        let stub = (self.env.0.durable_object(CLAX_SHELL_BINDING))
            .and_then(|ns| ns.get_by_name(aid.as_str()))
            .map_err(io)?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = Request::new_with_init(&format!("http://{CLAX_SHELL_INTERNAL}{path}"), &init)
            .map_err(io)?;
        let mut res = stub.fetch_with_request(req).await.map_err(io)?;
        match res.status_code() {
            200 => Ok(res),
            404 => Err(CoreError::NotFound),
            status => {
                let text = res.text().await.unwrap_or_default();
                Err(io(format!(
                    "the shell object of {aid} answered {status}: {text}"
                )))
            }
        }
    }
}

/// The calls hold the runtime's objects, which are not `Send`; a Worker
/// runs on one thread, so [`worker::send::SendFuture`] meets the trait's
/// bound natively (for the crate's native build) as on wasm32.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AccessHost for WorkerAccess {
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> clax_core::Result<AccessReply> {
        let body = serde_json::to_string(&op).map_err(io)?;
        worker::send::SendFuture::new(async move {
            let mut res = self.post(aid, CALL_PATH, body).await?;
            let text = res.text().await.map_err(io)?;
            serde_json::from_str::<AccessReply>(&text).map_err(io)
        })
        .await
    }

    async fn erase(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        worker::send::SendFuture::new(async move {
            self.post(aid, ERASE_PATH, String::new()).await.map(drop)
        })
        .await
    }
}

/// A clax's own server's way to its shell object: [`WorkerAccess`], and,
/// when the shell object holds no record yet (the instance has not moved
/// it there), the instance asked to move it
/// ([`crate::clax::MOVE_PATH`]), then the shell object asked again. A
/// clax the instance does not hold stays `NotFound`.
pub struct ClaxAccess {
    shell: WorkerAccess,
    env: worker::send::SendWrapper<Env>,
    /// With the test routes on, renewals pass [`test_renewals`]' gate.
    gated: bool,
}

/// How the test routes' gate lets a clax's renewals through
/// (`POST /_worker/clax-renewals`, `crate::clax`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Renewals {
    /// As the shell object answers them.
    #[default]
    Answered,
    /// Not at all, as a shell object not reached.
    Unanswered,
    /// Each refused.
    Refused,
}

thread_local! {
    /// The test routes' gate on each clax's renewals, and the renewals it
    /// held back: in the isolate's memory alone, read only with the test
    /// routes on (a Worker isolate runs on one thread).
    static GATES: RefCell<std::collections::HashMap<String, (Renewals, u64)>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Sets how clax `aid`'s renewals pass (the test routes alone).
pub(crate) fn set_renewals(aid: &str, mode: Renewals) {
    GATES.with(|g| g.borrow_mut().entry(aid.to_string()).or_default().0 = mode);
}

/// The renewals of clax `aid` the gate held back or refused.
pub(crate) fn renewals_held(aid: &str) -> u64 {
    GATES.with(|g| g.borrow().get(aid).map_or(0, |e| e.1))
}

/// `messages` past the test routes' gate on clax `aid`'s renewals: what
/// goes on to the shell object, and the answers of the renewals it
/// refused.
fn test_renewals(aid: &str, messages: Vec<ToShell>) -> (Vec<ToShell>, Vec<ToApp>) {
    let mode = GATES.with(|g| g.borrow().get(aid).map(|e| e.0).unwrap_or_default());
    if mode == Renewals::Answered {
        return (messages, Vec::new());
    }
    let (renewals, rest): (Vec<ToShell>, Vec<ToShell>) = messages
        .into_iter()
        .partition(|m| matches!(m, ToShell::Renew { .. }));
    GATES.with(|g| g.borrow_mut().entry(aid.to_string()).or_default().1 += renewals.len() as u64);
    let refused = match mode {
        Renewals::Refused => renewals
            .into_iter()
            .filter_map(|m| match m {
                ToShell::Renew { pass, generation } => {
                    Some(ToApp::Renewed(clax_core::access::messages::Renewed {
                        pass,
                        generation,
                        renewed: None,
                    }))
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    (rest, refused)
}

impl ClaxAccess {
    pub fn new(env: Env) -> ClaxAccess {
        let gated = crate::instance::var(&env, "CLAX_TEST_ROUTES") == "1";
        ClaxAccess {
            shell: WorkerAccess::new(env.clone()),
            env: worker::send::SendWrapper(env),
            gated,
        }
    }

    /// `op` on the shell object, asking the instance to move the record
    /// there when it holds none yet.
    async fn call_shell(&self, aid: &ArtifactId, op: AccessOp) -> clax_core::Result<AccessReply> {
        match self.shell.call(aid, op.clone()).await {
            Err(CoreError::NotFound) => {
                self.ask_move(aid).await?;
                self.shell.call(aid, op).await
            }
            other => other,
        }
    }

    /// Asks the instance to move `aid`'s record to its shell object.
    async fn ask_move(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        let env = self.env.0.clone();
        worker::send::SendFuture::new(async move {
            let mut init = worker::RequestInit::new();
            init.with_method(worker::Method::Post)
                .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
            let req = Request::new_with_init(
                &format!(
                    "http://{}{}",
                    crate::INSTANCE_INTERNAL,
                    crate::clax::MOVE_PATH
                ),
                &init,
            )
            .map_err(io)?;
            let res = crate::instance_stub(&env)
                .map_err(io)?
                .fetch_with_request(req)
                .await
                .map_err(io)?;
            match res.status_code() {
                200 => Ok(()),
                404 => Err(CoreError::NotFound),
                status => Err(io(format!(
                    "the instance answered {status} to move the access record of {aid}"
                ))),
            }
        })
        .await
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl AccessHost for ClaxAccess {
    async fn call(&self, aid: &ArtifactId, op: AccessOp) -> clax_core::Result<AccessReply> {
        let AccessOp::App { messages } = op else {
            return self.call_shell(aid, op).await;
        };
        if !self.gated {
            return self.call_shell(aid, AccessOp::App { messages }).await;
        }
        let (messages, refused) = test_renewals(aid.as_str(), messages);
        let mut reply = if messages.is_empty() {
            AccessReply::default()
        } else {
            self.call_shell(aid, AccessOp::App { messages }).await?
        };
        reply.to_app.extend(refused);
        Ok(reply)
    }

    async fn erase(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        self.shell.erase(aid).await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    #[test]
    fn a_failing_resend_waits_twice_as_long_each_time_up_to_the_outbox_s_most() {
        let waits: Vec<u64> = (1..=7).map(|n| super::backoff(n).as_secs()).collect();
        assert_eq!(waits, [30, 60, 120, 240, 480, 600, 600]);
        assert_eq!(super::backoff(u32::MAX).as_secs(), 600);
    }
}
