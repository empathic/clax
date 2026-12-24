//! Each clax's shell object: [`ClaxShellDo`], a Durable Object named by the
//! clax's artifact ID (`CLAX_SHELL`, `get_by_name(<artifact ID>)`), holds
//! the clax's live sockets on the app host (`GET /api/artifacts/<ID>/live`:
//! pointers, selections, typing and comment drafts,
//! `clax_server::routes::live_layers`) on a hub of its own, so what a
//! person's pointer sends never reaches the instance's object.
//!
//! It runs no server and keeps nothing in its storage: one
//! `clax_realtime::live_layers::LiveLayers`, the sockets (accepted with
//! the hibernation API, the runtime answering their `ping` itself) and each
//! socket's attachment: its key, its artifact, whether the instance holds a
//! seat for it, and the credentials it was opened with
//! (`clax_http::identity::SocketCredentials`, never a cookie or a token).
//!
//! # Who a socket speaks for
//!
//! The object cannot check a request's credentials. The Worker sends it the
//! app host's WebSocket upgrades of that path alone ([`crate::app_live`]);
//! it asks the instance to decide each ([`LIVE_PATH`] at
//! `crate::INSTANCE_INTERNAL`, the request's own headers but for the
//! upgrade's, with the host and path it came to and the socket's seat
//! connection key, `clax_realtime::live_layers::held_seat_conn` of a key the
//! object made). The instance runs it through its own router as it would
//! have served it, refusing it as it would have, and answers an admission
//! with `clax_server::routes::live_layers::LiveDecided` rather than open a
//! socket: the person, whether they read comments, and whether it took
//! their live seat under that key (the seats stay the instance's, where the
//! stream's topics and the writes are checked against them). A refusal is
//! the answer as the instance gave it; `no_seat` is a socket closed 4429
//! as it opens. The object counts the sockets it holds against each
//! client's cap (`clax_http::socket_caps`), by itself: the instance does
//! not count them.
//!
//! An object woken from hibernation has an empty hub: at its first event,
//! a socket's close included, it asks the instance to decide every open
//! socket it holds again, in one call ([`LIVE_AGAIN_PATH`], by each one's
//! kept credentials), and each joins again and is sent its welcome, or is
//! closed (1008 when it may no longer open, 4429 with no seat, 1013 when
//! the instance did not answer: the page opens it again). Every event that
//! arrives meanwhile waits for that answer. A second welcome on one socket
//! tells its page that the hub started over: the page drops the others'
//! layers and sends its own again (`web/shell/src/view/live-view.ts`).
//!
//! A socket that closes gives its seat back, once ([`LIVE_LEFT_PATH`], the
//! keys of the closed sockets), and so does an upgrade that fails after
//! the instance was asked. A call that fails leaves the key on the seat at
//! the instance: the seat is released as any is, once its person has had
//! no input for `clax_core::seats::SEAT_IDLE_MS`. The instance keeps these
//! keys with its seats across its own wakes (`clax_core::seats::KeptSeat`).
//!
//! # What the instance tells it
//!
//! At [`CLAX_SHELL_INTERNAL`], which the Worker never forwards (it answers
//! any request for `/_internal/` with 404, whatever its host):
//!
//! - `POST /_internal/clax-shell/close` ([`Close`] as JSON): closes the
//!   sockets named by their seat connection keys, or all of them, with a
//!   code and reason; 204. The instance sends it when a seat one of them
//!   held was released for want of input (4429 `seat_idle`,
//!   [`Host::close_unseated`]) and when the artifact was deleted (4410, all
//!   of them; the object then gives back the seats they held).
//!
//! Neither call waits on the other's answer: the instance sends a close
//! from a task of its own, and the object gives seats back after it
//! answered.
//!
//! With `CLAX_TEST_ROUTES` = `1` the Worker forwards two test routes here
//! (`crate::shell_test_route`): `GET /_worker/clax-shell/<ID>` answers
//! `{sockets, joined}`, the sockets the object holds and those its hub
//! carries; `POST /_worker/clax-shell/<ID>/forget` drops what its sockets
//! carry, the sockets kept, as a wake from hibernation finds them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

use clax_http::identity::SocketCredentials;
use clax_http::socket_caps::{SocketCaps, SocketClient};
use clax_realtime::live_layers::{HELD_SEAT_CONN_PREFIX, LiveLayers, held_seat_conn};
use clax_server::routes::live_layers::{
    CLOSE_DELETED, CLOSE_NO_SEAT, LiveDecideOnly, LiveDecided, LiveSocket, LiveStep,
};
use serde::{Deserialize, Serialize};
use worker::{
    DurableObject, Env, Request, Response, Result, State, WebSocket, WebSocketIncomingMessage,
    WebSocketPair, durable_object,
};

use crate::instance::{Host, Instance};

/// The Durable Object binding of the shell objects (`wrangler.jsonc`).
pub const CLAX_SHELL_BINDING: &str = "CLAX_SHELL";
/// The host of the instance's calls to a shell object (see the module
/// docs).
pub const CLAX_SHELL_INTERNAL: &str = "clax-shell.internal";
/// The prefix of the paths a shell object calls at the instance.
pub(crate) const FROM_SHELL_PREFIX: &str = "/_internal/clax-shell/";
/// The instance's call to decide a live socket's caller.
const LIVE_PATH: &str = "/_internal/clax-shell/live";
/// The instance's call to decide again the callers of the live sockets an
/// object held before it lost what they carried.
const LIVE_AGAIN_PATH: &str = "/_internal/clax-shell/live-again";
/// The instance's call for live sockets that closed.
const LIVE_LEFT_PATH: &str = "/_internal/clax-shell/live-left";
/// A shell object's call to close sockets.
const CLOSE_PATH: &str = "/_internal/clax-shell/close";
/// The header naming the seat connection key of the socket a handed
/// request would open.
const LIVE_CONN: &str = "x-clax-live-conn";
/// The prefix of the test routes the Worker forwards (see the module docs).
pub(crate) const TEST_PREFIX: &str = "/_worker/clax-shell/";

/// The close of a socket whose caller the instance could not be asked
/// about: the page opens it again.
const CLOSE_TRY_AGAIN: (u16, &str) = (1013, "try again");

/// What a socket's attachment carries across hibernation (well under the
/// platform's 2,048 bytes: a hex key, an artifact ID and the credentials).
#[derive(Serialize, Deserialize)]
struct Attachment {
    sock: String,
    aid: String,
    /// Whether the instance holds a seat under the socket's key that it
    /// was not yet told to give back.
    #[serde(default)]
    seated: bool,
    /// Whether the object closed the socket, or heard it close: it is
    /// never joined again (the runtime may still list it).
    #[serde(default)]
    closed: bool,
    #[serde(flatten)]
    creds: SocketCredentials,
}

/// One socket to decide again ([`LIVE_AGAIN_PATH`]).
#[derive(Serialize, Deserialize)]
struct Again {
    artifact: String,
    conn: String,
    creds: SocketCredentials,
}

/// The body of [`LIVE_AGAIN_PATH`]; its answer is one
/// `Option<LiveDecided>` per socket, in order.
#[derive(Serialize, Deserialize)]
struct LiveAgain {
    sockets: Vec<Again>,
}

/// The body of [`LIVE_LEFT_PATH`].
#[derive(Serialize, Deserialize)]
struct LiveLeft {
    artifact: String,
    conns: Vec<String>,
}

/// The body of [`CLOSE_PATH`]: the sockets to close, by seat connection
/// key (`None`: every socket the object holds), and what to close them
/// with.
#[derive(Serialize, Deserialize)]
struct Close {
    #[serde(default)]
    conns: Option<Vec<String>>,
    code: u16,
    reason: String,
}

/// A socket and what it carries.
struct Held {
    ws: WebSocket,
    live: LiveSocket,
}

/// Marks `ws` closed in its attachment and answers what it carried before:
/// `None` for a socket with no attachment. With `unseat`, the attachment
/// also says its seat is given back.
fn mark_closed(ws: &WebSocket, unseat: bool) -> Option<Attachment> {
    let att = ws.deserialize_attachment::<Attachment>().ok().flatten()?;
    if !att.closed || (unseat && att.seated) {
        let now = Attachment {
            sock: att.sock.clone(),
            aid: att.aid.clone(),
            seated: att.seated && !unseat,
            closed: true,
            creds: att.creds.clone(),
        };
        let _ = ws.serialize_attachment(&now);
    }
    Some(att)
}

/// What one object holds in memory.
struct Shell {
    hub: Arc<LiveLayers>,
    sockets: RefCell<HashMap<String, Held>>,
    caps: Arc<SocketCaps>,
}

impl Shell {
    /// Sends every socket the batches its hub queued for it.
    fn drain(&self) {
        let mut sockets = self.sockets.borrow_mut();
        let mut ended = Vec::new();
        for (key, held) in sockets.iter_mut() {
            for step in held.live.drain() {
                match step {
                    LiveStep::Send(t) => {
                        let _ = held.ws.send_with_str(t);
                    }
                    LiveStep::Close(c, r) => {
                        mark_closed(&held.ws, false);
                        let _ = held.ws.close(Some(c), Some(r));
                        ended.push(key.clone());
                    }
                }
            }
        }
        for key in ended {
            sockets.remove(&key);
        }
    }
}

/// One clax's shell object (see the module docs).
#[durable_object]
pub struct ClaxShellDo {
    state: State,
    env: Env,
    shell: Rc<Shell>,
    /// Whether the sockets the object found at its start were decided
    /// again; held while they are, so every event waits for it.
    revived: tokio::sync::Mutex<bool>,
}

/// POSTs `body` as JSON to `path` on the instance's object, bounded
/// (`crate::clax::INSTANCE_CALL_TIMEOUT`): its answer, whatever its
/// status.
async fn to_instance(env: &Env, path: &str, body: String) -> Result<Response> {
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post)
        .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
    let req = Request::new_with_init(&format!("http://{}{path}", crate::INSTANCE_INTERNAL), &init)?;
    let stub = crate::instance_stub(env)?;
    crate::clax::bounded(path, stub.fetch_with_request(req)).await
}

/// Tells the instance that the live sockets of `aid` under `conns` closed
/// ([`LIVE_LEFT_PATH`]); a failure is logged, and their seats are released
/// as idle ones are.
async fn tell_left(env: &Env, aid: &str, conns: Vec<String>) {
    if conns.is_empty() {
        return;
    }
    let body = serde_json::json!({ "artifact": aid, "conns": conns }).to_string();
    match to_instance(env, LIVE_LEFT_PATH, body).await {
        Ok(res) if (200..300).contains(&res.status_code()) => {}
        Ok(res) => worker::console_warn!(
            "{aid}'s closed live sockets were not told to the instance: it answered {}",
            res.status_code()
        ),
        Err(e) => {
            worker::console_warn!("{aid}'s closed live sockets were not told to the instance: {e}")
        }
    }
}

/// An API error as the server answers it.
fn refused(status: axum::http::StatusCode, code: &'static str, message: &str) -> Result<Response> {
    use axum::response::IntoResponse;
    Response::try_from(clax_http::error::ApiError::new(status, code, message).into_response())
}

impl ClaxShellDo {
    /// Asks the instance who `req`, a live socket's upgrade on the app
    /// host, speaks for ([`LIVE_PATH`]): its answer, `200` with a
    /// [`LiveDecided`], or the refusal it gives such a request.
    async fn decide(
        &self,
        req: &Request,
        url: &worker::Url,
        aid: &str,
        conn: &str,
    ) -> Result<Response> {
        let headers = crate::clax::decided_by(req.headers())?;
        let host = req.headers().get("host")?.unwrap_or_default();
        headers.set(crate::clax::HANDED_HOST, &host)?;
        // The path with the ID as this object was named by it, never as
        // the request spelled it: the instance decides for that artifact.
        let path = format!("/api/artifacts/{aid}/live");
        let pq = match url.query() {
            Some(q) => format!("{path}?{q}"),
            None => path,
        };
        headers.set(crate::clax::HANDED_PATH, &pq)?;
        headers.set(LIVE_CONN, conn)?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post).with_headers(headers);
        let call = Request::new_with_init(
            &format!("http://{}{LIVE_PATH}", crate::INSTANCE_INTERNAL),
            &init,
        )?;
        let stub = crate::instance_stub(&self.env)?;
        crate::clax::bounded("a live socket's decision", stub.fetch_with_request(call)).await
    }

    /// A live socket's upgrade the Worker sent here: decided by the
    /// instance, then opened on this object's hub.
    async fn open(&self, req: Request, url: &worker::Url, aid: &str) -> Result<Response> {
        self.revive().await;
        let sock = crate::instance::random_hex(16)?;
        let conn = held_seat_conn(&sock);
        // Once the instance was asked it may hold a seat under `conn`:
        // every way out that leaves no socket gives it back, after the
        // answer (a key the instance does not hold is ignored there).
        let give_back = || {
            let (env, aid, conn) = (self.env.clone(), aid.to_string(), conn.clone());
            self.state
                .wait_until(async move { tell_left(&env, &aid, vec![conn]).await });
        };
        let mut res = match self.decide(&req, url, aid, &conn).await {
            Ok(r) => r,
            Err(e) => {
                worker::console_warn!("{aid}'s live socket's caller was not decided: {e}");
                give_back();
                return crate::clax::instance_unreachable();
            }
        };
        if res.status_code() != 200 {
            return Ok(res);
        }
        let decided = match res.json::<LiveDecided>().await {
            Ok(d) => d,
            Err(e) => {
                give_back();
                return Err(e);
            }
        };
        let (person, text, seated, creds) = match decided {
            LiveDecided::Admitted {
                person,
                text,
                seated,
                creds,
            } => (person, text, seated, creds),
            LiveDecided::NoSeat => {
                let pair = WebSocketPair::new()?;
                self.state.accept_web_socket(&pair.server);
                let _ = pair
                    .server
                    .close(Some(CLOSE_NO_SEAT), Some(clax_core::seats::NO_SEAT_CODE));
                return Response::from_websocket(pair.client);
            }
        };
        let slot = match self.shell.caps.admit(&SocketClient::of_credentials(&creds)) {
            Ok(s) => s,
            Err(e) => {
                use axum::response::IntoResponse;
                give_back();
                return Response::try_from(e.into_response());
            }
        };
        let pair = match WebSocketPair::new() {
            Ok(p) => p,
            Err(e) => {
                give_back();
                return Err(e);
            }
        };
        self.state.accept_web_socket(&pair.server);
        let att = Attachment {
            sock: sock.clone(),
            aid: aid.to_string(),
            seated,
            closed: false,
            creds,
        };
        if let Err(e) = pair.server.serialize_attachment(&att) {
            let _ = pair.server.close(Some(1011), Some("no attachment"));
            give_back();
            return Err(e);
        }
        let (live, welcome) = LiveSocket::open_decided(&self.shell.hub, aid, &person, text);
        let _ = pair.server.send_with_str(welcome);
        self.shell.sockets.borrow_mut().insert(
            sock,
            Held {
                ws: pair.server,
                live: live.holding(slot),
            },
        );
        self.shell.drain();
        Response::from_websocket(pair.client)
    }

    /// What every event starts with, or, for a socket's close, goes on
    /// with: the open sockets the object holds but carries nothing for
    /// (accepted before it hibernated or was evicted) decided again by the
    /// instance, in one call, and joined again or closed (see the module
    /// docs). An event that arrives while the instance is asked waits here
    /// for its answer.
    async fn revive(&self) {
        let mut revived = self.revived.lock().await;
        if *revived {
            return;
        }
        *revived = true;
        let mut lost: Vec<(WebSocket, Attachment)> = Vec::new();
        for ws in self.state.get_websockets() {
            let Ok(Some(att)) = ws.deserialize_attachment::<Attachment>() else {
                let _ = ws.close(Some(1011), Some("no attachment"));
                continue;
            };
            if !att.closed && !self.shell.sockets.borrow().contains_key(&att.sock) {
                lost.push((ws, att));
            }
        }
        if lost.is_empty() {
            return;
        }
        let asked = LiveAgain {
            sockets: lost
                .iter()
                .map(|(_, a)| Again {
                    artifact: a.aid.clone(),
                    conn: held_seat_conn(&a.sock),
                    creds: a.creds.clone(),
                })
                .collect(),
        };
        let answered: Option<Vec<Option<LiveDecided>>> = async {
            let body = serde_json::to_string(&asked).ok()?;
            let mut res = to_instance(&self.env, LIVE_AGAIN_PATH, body).await.ok()?;
            if res.status_code() != 200 {
                return None;
            }
            res.json().await.ok()
        }
        .await;
        let Some(answers) = answered.filter(|a| a.len() == lost.len()) else {
            worker::console_warn!(
                "the instance did not decide a shell object's live sockets again"
            );
            for (ws, _) in lost {
                mark_closed(&ws, false);
                let _ = ws.close(Some(CLOSE_TRY_AGAIN.0), Some(CLOSE_TRY_AGAIN.1));
            }
            return;
        };
        // The seats the instance took again for sockets that closed while
        // it was asked.
        let mut left: HashMap<String, Vec<String>> = HashMap::new();
        for ((ws, mut att), answer) in lost.into_iter().zip(answers) {
            let closed = ws
                .deserialize_attachment::<Attachment>()
                .ok()
                .flatten()
                .is_none_or(|now| now.closed);
            if closed {
                if matches!(answer, Some(LiveDecided::Admitted { seated: true, .. })) {
                    left.entry(att.aid)
                        .or_default()
                        .push(held_seat_conn(&att.sock));
                }
                continue;
            }
            match answer {
                Some(LiveDecided::Admitted {
                    person,
                    text,
                    seated,
                    creds,
                }) => {
                    // Admitted once already: counted again, not refused.
                    let slot = self.shell.caps.hold(&SocketClient::of_credentials(&creds));
                    if att.seated != seated {
                        att.seated = seated;
                        let _ = ws.serialize_attachment(&att);
                    }
                    let (live, welcome) =
                        LiveSocket::open_decided(&self.shell.hub, &att.aid, &person, text);
                    let _ = ws.send_with_str(welcome);
                    self.shell.sockets.borrow_mut().insert(
                        att.sock,
                        Held {
                            ws,
                            live: live.holding(slot),
                        },
                    );
                }
                Some(LiveDecided::NoSeat) => {
                    mark_closed(&ws, true);
                    let _ = ws.close(Some(CLOSE_NO_SEAT), Some(clax_core::seats::NO_SEAT_CODE));
                }
                None => {
                    mark_closed(&ws, true);
                    let _ = ws.close(Some(1008), Some("the live socket could not be reopened"));
                }
            }
        }
        if !left.is_empty() {
            let env = self.env.clone();
            self.state.wait_until(async move {
                for (aid, conns) in left {
                    tell_left(&env, &aid, conns).await;
                }
            });
        }
        self.shell.drain();
    }

    /// Closes the sockets `close` names, those the hub carries nothing for
    /// among them. A socket named by its key lost its seat already; when
    /// all are named, the seats they held are given back after the answer.
    fn close(&self, close: &Close) {
        let mut left: HashMap<String, Vec<String>> = HashMap::new();
        for ws in self.state.get_websockets() {
            let Ok(Some(att)) = ws.deserialize_attachment::<Attachment>() else {
                continue;
            };
            let conn = held_seat_conn(&att.sock);
            if att.closed || close.conns.as_ref().is_some_and(|c| !c.contains(&conn)) {
                continue;
            }
            self.shell.sockets.borrow_mut().remove(&att.sock);
            mark_closed(&ws, true);
            let _ = ws.close(Some(close.code), Some(close.reason.as_str()));
            if close.conns.is_none() && att.seated {
                left.entry(att.aid).or_default().push(conn);
            }
        }
        if !left.is_empty() {
            let env = self.env.clone();
            self.state.wait_until(async move {
                for (aid, conns) in left {
                    tell_left(&env, &aid, conns).await;
                }
            });
        }
        self.shell.drain();
    }

    /// Drops what closed socket `ws` carried, and gives its seat back if
    /// that was not done yet.
    async fn forget(&self, ws: &WebSocket) {
        let Some(att) = mark_closed(ws, true) else {
            return;
        };
        self.shell.sockets.borrow_mut().remove(&att.sock);
        self.shell.drain();
        if att.seated {
            tell_left(&self.env, &att.aid, vec![held_seat_conn(&att.sock)]).await;
        }
    }

    /// The test routes (see the module docs), `rest` the path after
    /// [`TEST_PREFIX`] and the artifact's ID.
    fn test_route(&self, method: worker::Method, rest: &str) -> Result<Response> {
        match (method, rest) {
            (worker::Method::Get, "") => Response::from_json(&serde_json::json!({
                "sockets": self.state.get_websockets().len(),
                "joined": self.shell.sockets.borrow().len(),
            })),
            (worker::Method::Post, "/forget") => {
                self.shell.sockets.borrow_mut().clear();
                if let Ok(mut revived) = self.revived.try_lock() {
                    *revived = false;
                }
                Response::empty().map(|r| r.with_status(204))
            }
            _ => Response::error("Not found", 404),
        }
    }
}

impl DurableObject for ClaxShellDo {
    fn new(state: State, env: Env) -> Self {
        crate::log::init();
        // The runtime answers the page's keep-alive without waking us.
        if let Ok(pair) = worker::worker_sys::WebSocketRequestResponsePair::new("ping", "pong") {
            state.set_websocket_auto_response(&pair);
        }
        let clock: Arc<dyn clax_core::working::Clock> = Arc::new(clax_core::working::SystemClock);
        let shell = Rc::new(Shell {
            hub: Arc::new(LiveLayers::new(clock)),
            sockets: RefCell::default(),
            caps: Arc::new(SocketCaps::default()),
        });
        // The hub wakes this task whenever a flush queued batches.
        let wake = Arc::new(tokio::sync::Notify::new());
        let tell = wake.clone();
        shell.hub.on_queue(Arc::new(move || tell.notify_one()));
        let weak: Weak<Shell> = Rc::downgrade(&shell);
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                wake.notified().await;
                let Some(shell) = weak.upgrade() else { return };
                shell.drain();
            }
        });
        ClaxShellDo {
            state,
            env,
            shell,
            revived: tokio::sync::Mutex::new(false),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let url = req.url()?;
        if url.host_str() == Some(CLAX_SHELL_INTERNAL) {
            if url.path() == CLOSE_PATH && req.method() == worker::Method::Post {
                let close: Close = match req.json().await {
                    Ok(c) => c,
                    Err(e) => return Response::error(format!("{e}"), 400),
                };
                self.close(&close);
                return Response::empty().map(|r| r.with_status(204));
            }
            let test = crate::instance::var(&self.env, "CLAX_TEST_ROUTES") == "1";
            if let Some((_, rest)) = crate::shell_test_route(url.path()).filter(|_| test) {
                return self.test_route(req.method(), rest);
            }
            return Response::error("Not found", 404);
        }
        let Some(aid) = crate::app_live(url.path()) else {
            return Response::error("Not found", 404);
        };
        if !crate::is_websocket_upgrade(&req) {
            return refused(
                axum::http::StatusCode::UPGRADE_REQUIRED,
                "websocket_required",
                "the live layers ride a WebSocket",
            );
        }
        self.open(req, &url, aid.as_str()).await
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        self.revive().await;
        let WebSocketIncomingMessage::String(t) = message else {
            return Ok(());
        };
        let Ok(Some(att)) = ws.deserialize_attachment::<Attachment>() else {
            return Ok(());
        };
        let step = match self.shell.sockets.borrow_mut().get_mut(&att.sock) {
            Some(held) => held.live.message(&t),
            // A socket the object no longer carries (closed): dropped.
            None => return Ok(()),
        };
        match step {
            Some(LiveStep::Send(r)) => {
                let _ = ws.send_with_str(r);
            }
            Some(LiveStep::Close(c, r)) => {
                let _ = ws.close(Some(c), Some(r));
                self.forget(&ws).await;
            }
            None => {}
        }
        self.shell.drain();
        Ok(())
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _clean: bool,
    ) -> Result<()> {
        self.forget(&ws).await;
        let _ = ws.close(Some(1000), Some("closed"));
        // A close that woke the object: the others join its hub again.
        self.revive().await;
        Ok(())
    }

    async fn websocket_error(&self, ws: WebSocket, _error: worker::Error) -> Result<()> {
        self.forget(&ws).await;
        self.revive().await;
        Ok(())
    }
}

/// POSTs `close` to `aid`'s shell object ([`CLOSE_PATH`]); a failure is
/// logged: a socket it would have closed is decided again, and closed
/// then, when its object next wakes from hibernation.
async fn close_at(env: &Env, aid: &str, close: &Close) {
    let sent = async {
        let stub = env.durable_object(CLAX_SHELL_BINDING)?.get_by_name(aid)?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(
                &serde_json::to_string(close)?,
            )));
        let req =
            Request::new_with_init(&format!("http://{CLAX_SHELL_INTERNAL}{CLOSE_PATH}"), &init)?;
        match clax_rt::time::timeout(
            crate::clax::INSTANCE_CALL_TIMEOUT,
            stub.fetch_with_request(req),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err(worker::Error::RustError("it did not answer in time".into())),
        }
    };
    match sent.await {
        Ok(res) if (200..300).contains(&res.status_code()) => {}
        Ok(res) => worker::console_warn!(
            "{aid}'s shell object answered a close with {}",
            res.status_code()
        ),
        Err(e) => worker::console_warn!("{aid}'s shell object was not told to close: {e}"),
    }
}

/// Closes every live socket of deleted artifact `aid` (4410), as the
/// instance closes its own.
pub(crate) async fn close_deleted(env: &Env, aid: &str) {
    let close = Close {
        conns: None,
        code: CLOSE_DELETED,
        reason: "artifact deleted".into(),
    };
    close_at(env, aid, &close).await;
}

/// The seat connections of live sockets the shell objects hold whose seats
/// the instance released for want of input, by artifact, until their
/// objects are told ([`Host::close_unseated`]).
#[derive(Clone, Default)]
pub(crate) struct Unseated(Arc<Mutex<Vec<(String, String)>>>);

impl Unseated {
    /// Hears `seats`' releases from now on.
    pub(crate) fn listen(&self, seats: &clax_http::seats::LiveSeats) {
        let queue = self.0.clone();
        seats.on_idle(Arc::new(move |r: &clax_core::seats::Released| {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            for c in r
                .conns
                .iter()
                .filter(|c| c.starts_with(HELD_SEAT_CONN_PREFIX))
            {
                q.push((r.artifact.clone(), c.clone()));
            }
        }));
    }

    fn take(&self) -> HashMap<String, Vec<String>> {
        let mut by_artifact: HashMap<String, Vec<String>> = HashMap::new();
        for (aid, conn) in self.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            by_artifact.entry(aid).or_default().push(conn);
        }
        by_artifact
    }
}

impl Host {
    /// In the instance role, after every event: tells each shell object
    /// which of its live sockets lost their seat for want of input (4429
    /// `seat_idle`, as the instance closes its own), from a task of its
    /// own, so the event's answer never waits for a shell object.
    pub(crate) fn close_unseated(&self, inst: &Instance) {
        let mut released = inst.unseated.take();
        // A socket decided again since (its person came back past the idle
        // time, and the take released the old seat first) holds a seat.
        for (aid, conns) in &mut released {
            conns.retain(|c| !inst.app.seats.holds(aid, c));
        }
        released.retain(|_, conns| !conns.is_empty());
        if released.is_empty() {
            return;
        }
        let env = self.env.clone();
        self.state.wait_until(async move {
            for (aid, conns) in released {
                let close = Close {
                    conns: Some(conns),
                    code: CLOSE_NO_SEAT,
                    reason: clax_core::seats::IDLE_CODE.into(),
                };
                close_at(&env, &aid, &close).await;
            }
        });
    }

    /// A call of a clax's shell object to the instance (see the module
    /// docs): a live socket's caller decided, decided again, or its close
    /// taken.
    pub(crate) async fn answer_shell(
        &self,
        inst: &Rc<Instance>,
        url: &worker::Url,
        mut req: Request,
    ) -> Result<Response> {
        let path = url.path();
        let count = |i: usize| {
            let mut c = self.from_shells.get();
            c[i] += 1;
            self.from_shells.set(c);
        };
        let out = if path == LIVE_PATH && req.method() == worker::Method::Post {
            count(0);
            self.decide_live_here(inst, req).await
        } else if path == LIVE_AGAIN_PATH && req.method() == worker::Method::Post {
            count(1);
            let asked: LiveAgain = match req.json().await {
                Ok(a) => a,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let mut answers: Vec<Option<LiveDecided>> = Vec::with_capacity(asked.sockets.len());
            for s in &asked.sockets {
                answers.push(if s.conn.starts_with(HELD_SEAT_CONN_PREFIX) {
                    clax_server::routes::live_layers::decide_again(
                        &inst.app,
                        &s.artifact,
                        &s.creds,
                        &s.conn,
                    )
                    .await
                } else {
                    None
                });
            }
            Response::from_json(&answers)
        } else if path == LIVE_LEFT_PATH && req.method() == worker::Method::Post {
            count(2);
            let left: LiveLeft = match req.json().await {
                Ok(l) => l,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            for conn in &left.conns {
                if clax_server::routes::live_layers::left(&inst.app, &left.artifact, conn) {
                    count(3);
                }
            }
            Response::empty().map(|r| r.with_status(204))
        } else {
            Response::error("Not found", 404)
        };
        inst.settle().await;
        self.schedule(inst).await;
        out
    }

    /// A live socket's upgrade a shell object asks the instance to decide
    /// (see the module docs): the instance's own router admits it as it
    /// admits its own, with `LiveDecideOnly`, so a refusal is the one it
    /// gives, and an admission is answered with its decision.
    async fn decide_live_here(&self, inst: &Rc<Instance>, req: Request) -> Result<Response> {
        let header = |n: &str| req.headers().get(n).ok().flatten().unwrap_or_default();
        let (host, pq, conn) = (
            header(crate::clax::HANDED_HOST),
            header(crate::clax::HANDED_PATH),
            header(LIVE_CONN),
        );
        if !conn.starts_with(HELD_SEAT_CONN_PREFIX) {
            return Response::error("no seat connection", 400);
        }
        let mut hold = self.bodies.hold();
        let mut req = match crate::instance::http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        *req.method_mut() = axum::http::Method::GET;
        *req.uri_mut() = pq
            .parse()
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let h = req.headers_mut();
        for n in [
            crate::clax::HANDED_HOST,
            crate::clax::HANDED_PATH,
            LIVE_CONN,
        ] {
            h.remove(n);
        }
        match axum::http::HeaderValue::from_str(&host) {
            Ok(v) => {
                h.insert(axum::http::header::HOST, v);
            }
            Err(_) => return Response::error("no host", 400),
        }
        h.insert(
            axum::http::header::UPGRADE,
            axum::http::HeaderValue::from_static("websocket"),
        );
        req.extensions_mut().insert(LiveDecideOnly { conn });
        use tower_service::Service;
        let res = inst
            .router
            .clone()
            .call(req)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        Response::try_from(res)
    }
}
